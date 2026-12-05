package gitstat.phone

import androidx.compose.animation.core.AnimationState
import androidx.compose.animation.core.animateDecay
import androidx.compose.animation.rememberSplineBasedDecay
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculateCentroid
import androidx.compose.foundation.gestures.calculatePan
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.PointerEvent
import androidx.compose.ui.input.pointer.PointerInputChange
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChange
import androidx.compose.ui.input.pointer.util.VelocityTracker
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import gitstat.core.Cards
import gitstat.core.Group
import gitstat.core.Level
import gitstat.core.Repo
import gitstat.core.Tree
import gitstat.core.Unit as TickUnit
import gitstat.core.groups
import gitstat.core.moment
import gitstat.core.slotGroups
import gitstat.core.slotWords
import gitstat.core.spanWords
import gitstat.core.tiers
import gitstat.core.weekday
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.ln
import kotlin.math.roundToInt

/** A commit's card under an open row's tree, the plates a stack shows behind it, and the gaps around. */
private val CARD_W = 184.dp
private val CARD_H = 196.dp
private val PLATE = 3.dp
private const val PLATES = 2
private val CARD_GAP = 8.dp
/** From the tree's band down to the cards, which their stems cross. */
private val STEM = 16.dp
/** Under the cards. */
private val MARGIN = 10.dp
/** Stems drawn into one stack, at most. */
private const val STEMS = 8
/** The ruler's height, and its row of layouts under it. */
private val RULER = 46.dp
private val LAYOUTS = 34.dp
private val INFO = 22.dp

/** A card's width, for the stack view's columns. */
@Composable
fun cardWidth(): Dp = CARD_W * cardScale()

/** Card sizes grow with the font, a little. */
@Composable
private fun cardScale(): Float = LocalDensity.current.fontScale.coerceIn(1f, 1.35f)

/** Px between slots: a card and the gap between cards, and a hair more so that neighbours never stack. */
@Composable
fun slotPx(): Float = with(LocalDensity.current) { (CARD_W * cardScale() + CARD_GAP + 2.dp).toPx() }

/** Px an open row takes below its tree band. */
@Composable
fun belowPx(): Float = with(LocalDensity.current) { (STEM + CARD_H * cardScale() + PLATE * PLATES + MARGIN).toPx() }

/** Draws frames while anything of the chronology moves, from each change on. */
@Composable
fun ChronoTicker(state: ChronoState) {
    LaunchedEffect(state.version) {
        do {
            withFrameNanos { state.frame = it }
        } while (state.moving(state.frame))
        state.frame = System.nanoTime()
        state.big?.let { state.bigShut() }
    }
}

/**
 * The chronology's touches on [state]'s strips and ruler: a sideways drag pans the ruler (and
 * flings it), a pinch zooms it about the point between the fingers; a drag up or down is left
 * to the list.
 */
@Composable
fun Modifier.chronoGestures(state: ChronoState): Modifier {
    val scope = rememberCoroutineScope()
    val decay = rememberSplineBasedDecay<Float>()
    var fling by remember { mutableStateOf<Job?>(null) }
    return pointerInput(state) {
        awaitEachGesture {
            val down = awaitFirstDown(requireUnconsumed = false)
            fling?.cancel()
            val touch = ChronoTouch(state, down, viewConfiguration.touchSlop)
            while (touch.take(awaitPointerEvent())) Unit
            val tracker = touch.tracker
            when (touch.mode) {
                1 -> {
                    val v = tracker.calculateVelocity().x
                    fling = scope.launch {
                        val start = state.pan
                        AnimationState(0f, v).animateDecay(decay) {
                            if (!state.panTo(start + value)) cancelAnimation()
                        }
                    }
                }
                2 -> state.pinchEnd(touch.lastX)
            }
        }
    }
}

/** One gesture on the chronology, from [down]: a sideways drag pans, two fingers pinch, a drag up or down is the list's. */
private class ChronoTouch(private val state: ChronoState, down: PointerInputChange, private val slop: Float) {
    /** 0 undecided, 1 panning, 2 pinching, -1 the list's. */
    var mode = 0
        private set
    /** The pinch's centre, or the finger, across. */
    var lastX = down.position.x
        private set
    val tracker = VelocityTracker().apply { addPosition(down.uptimeMillis, down.position) }
    private var total = Offset.Zero

    /** Takes [ev]; false once every finger is up. */
    fun take(ev: PointerEvent): Boolean {
        val pressed = ev.changes.filter { it.pressed }
        if (pressed.isEmpty()) return false
        when {
            pressed.size >= 2 && mode != -1 -> pinch(ev)
            mode == -1 -> Unit
            // One finger left after a pinch: it waits for the rest.
            mode == 2 -> ev.changes.forEach { it.consume() }
            else -> drag(pressed[0])
        }
        return true
    }

    private fun pinch(ev: PointerEvent) {
        val c = ev.calculateCentroid(useCurrent = true)
        if (mode != 2) {
            mode = 2
            state.pinchStart()
        } else {
            state.pinch(ev.calculateZoom(), c.x, ev.calculatePan().x)
        }
        lastX = c.x
        ev.changes.forEach { it.consume() }
    }

    private fun drag(ch: PointerInputChange) {
        val d = ch.positionChange()
        total += d
        if (mode == 0) {
            if (abs(total.x) > slop && abs(total.x) > abs(total.y)) mode = 1 else if (abs(total.y) > slop) mode = -1
        }
        if (mode == 1) {
            state.panTo(state.pan + d.x)
            tracker.addPosition(ch.uptimeMillis, ch.position)
            ch.consume()
        }
    }
}

/** An open strip's sizes, px. */
private class Geo(
    val right: Float,
    val step: Float,
    val band: Float,
    val cardW: Float,
    val cardH: Float,
    val plate: Float,
    val gap: Float,
    val stem: Float,
    val below: Float,
) {
    /** The newest dot's distance from the right end. */
    val pad get() = step / 2
}

/** A stack's card as drawn: its group, its left edge, and the commit it shows. */
private class Laid(val group: Group, val shown: Int)

/**
 * [repo]'s row opened into its chronology, [width] wide: its tree on top, each dot gliding from
 * its even step to when its commit was made as the row opens; under it, on stems from their
 * dots, the cards of its commits, those too close together stacked behind the newest. A tap on
 * a card flips to the stack's next commit,
 * a stack's count zooms in on it and its ⤢ opens it as a deck. A tap on the tree closes the
 * row the way it opened.
 */
@Composable
fun ChronoStrip(
    repo: Repo,
    tree: Tree,
    state: ChronoState,
    width: Dp,
    full: Dp,
    step: Dp,
    bandH: Dp,
    lanes: Int,
    lane: Dp,
    dot: Dp,
    gap: Dp,
    label: @Composable () -> Unit,
) {
    val c = LocalColors.current
    val dark = androidx.compose.foundation.isSystemInDarkTheme()
    val inks = remember(dark) { TreeInks(dark) }
    val density = LocalDensity.current
    val k = cardScale()
    val e = state.shown(repo.slug)
    val now = state.frame
    val scale = state.scale(now)
    val moments = remember(repo.commits) { repo.commits.indices.map { moment(repo.commits, it) } }
    LaunchedEffect(state.isOpen(repo.slug), e) { if (!state.isOpen(repo.slug) && e <= 0f) state.closed(repo.slug) }
    val below = belowPx()
    val px = with(density) {
        Geo(
            right = width.toPx(),
            step = step.toPx(),
            band = bandH.toPx(),
            cardW = (CARD_W * k).toPx(),
            cardH = (CARD_H * k).toPx(),
            plate = PLATE.toPx(),
            gap = CARD_GAP.toPx(),
            stem = STEM.toPx(),
            below = below,
        )
    }
    // What shows: the whole row's width, past the strip's end where the name goes.
    val view = with(density) { full.toPx() }
    val rows = RowXs(repo, scale, moments, px, e)
    val xs = FloatArray(tree.rows) { rows.at(it.toFloat()) }
    val cards = Cards(px.cardW, px.gap, px.plate * PLATES, 10f * density.density)
    val dots = xs.withIndex().map { it.index to it.value }
    val laid = layCards(repo, state, scale.slots != null, dots, view, cards)
    val big = state.big?.takeIf { it.slug == repo.slug }
    val be = big?.morph?.shown(now)?.first ?: 0f
    val height = px.band + e * px.below
    val top = px.band + px.stem
    // Stems and cards fade out as a deck opens over them.
    val alpha = e * (if (big != null) 1f - be else 1f)

    Box(
        Modifier.width(full)
            .height(with(density) { height.toDp() })
            .clipToBounds()
            .chronoGestures(state)
            .pointerInput(repo.slug) {
                // A tap on the tree closes the row the way it opened, as a tap on a closed strip opens it.
                detectTapGestures { at -> if (at.y <= px.band) state.toggle(repo.slug, open = false) }
            },
    ) {
        Canvas(Modifier.fillMaxSize()) {
            val pen = StripPen(this, tree, inks, xs, rows, px, view, lanes, lane.toPx())
            pen.edges()
            // The stems from the dots down to their cards: a stack's dots all lead to its one card.
            if (e > 0f) pen.stems(laid, top, alpha, dot.toPx())
            pen.dots(laid.map { it.group.rows[it.shown] }.toSet(), e, dot.toPx(), c.bg)
        }
        // The name, just past the newest commit: it pans and zooms with it.
        val nameX = (xs.firstOrNull() ?: (px.right - px.pad)) + px.pad + with(density) { gap.toPx() }
        Box(Modifier.offset { IntOffset(nameX.roundToInt(), 0) }) { label() }
        if (e > 0f) {
            StripCards(repo, tree, inks, state, laid, px, view, top, alpha) {
                piles(repo, xs, dots, px.cardW, scale.slots != null, cards)
            }
        }
    }
}

/** Where a row's commits sit across: evenly stepped while closed, moving to their times as it opens by [e]. */
private class RowXs(
    private val repo: Repo,
    private val scale: gitstat.core.Scale,
    private val moments: List<Double>,
    private val px: Geo,
    private val e: Float,
) {
    fun at(r: Float): Float {
        val even = px.right - px.pad - r * px.step
        if (e <= 0f) return even
        val n = repo.commits.size
        val ri = r.coerceAtLeast(0f).toInt()
        val at = when {
            ri < n -> scale.x(px.right, moments[ri])
            n > 0 -> scale.x(px.right, repo.commits.last().time.toDouble()) - px.step * (ri + 1 - n)
            else -> even
        }
        return even + (at - even) * e
    }
}

/** The stacks of an open row's cards in [view], each showing the commit picked or chosen in it. */
private fun layCards(repo: Repo, state: ChronoState, slots: Boolean, dots: List<Pair<Int, Float>>, view: Float, cards: Cards): List<Laid> =
    (if (slots) slotGroups(dots, view, cards) else groups(dots, view, cards)).map { g ->
        val lead = repo.commits[g.rows[0]].id
        val chosen = g.rows.indexOfFirst { repo.commits[it].id == state.chosen }
        Laid(g, (state.picks[lead] ?: chosen.takeIf { it >= 0 } ?: 0).coerceIn(0, g.rows.size - 1))
    }

/**
 * Every stack of the row, oldest first, laid out as in view but along the whole history: the
 * stack view pages through them. Grouped by day, week, month or year, a stack opens with its
 * neighbours in view beside it.
 */
private fun piles(repo: Repo, xs: FloatArray, dots: List<Pair<Int, Float>>, cardW: Float, slots: Boolean, cards: Cards): List<Pile> {
    val lo = (xs.minOrNull() ?: 0f) - cardW
    val hi = (xs.maxOrNull() ?: 0f) + cardW
    val all = dots.map { it.first to it.second - lo }
    val gs = if (slots) slotGroups(all, hi - lo, cards) else groups(all, hi - lo, cards)
    return gs.map { gr -> Pile(gr.rows.map { r -> repo.commits[r].id }, gr.left + lo) }.reversed()
}

/** The cards under an open row, each on its stack, [alpha] faded; ⤢ opens [piles] as a deck. */
@Composable
private fun StripCards(
    repo: Repo,
    tree: Tree,
    inks: TreeInks,
    state: ChronoState,
    laid: List<Laid>,
    px: Geo,
    view: Float,
    top: Float,
    alpha: Float,
    piles: () -> List<Pile>,
) {
    val density = LocalDensity.current
    for (l in laid) {
        val g = l.group
        if (g.left >= view || g.left + px.cardW <= 0f) continue
        val lead = repo.commits[g.rows[0]].id
        ChronoCard(
            repo, tree, inks, state, l,
            Modifier.offset { IntOffset(g.left.roundToInt(), top.roundToInt()) }
                .graphicsLayer { this.alpha = alpha },
            with(density) { px.cardW.toDp() }, with(density) { px.cardH.toDp() },
            zoom = { n -> state.zoom(n, g.attach) },
            open = {
                val all = piles()
                state.toggleBig(repo.slug, all, all.indexOfFirst { lead in it.ids }.coerceAtLeast(0))
            },
        )
    }
}

/** Draws an open row's tree on [d]: its edges, the stems down to its cards, and its dots. */
private class StripPen(
    private val d: DrawScope,
    private val tree: Tree,
    private val inks: TreeInks,
    private val xs: FloatArray,
    private val rows: RowXs,
    private val px: Geo,
    private val view: Float,
    private val lanes: Int,
    private val lane: Float,
) {
    private val mid = px.band / 2

    private fun y(l: Float): Float {
        val n = l.coerceAtMost((lanes - 1).toFloat())
        val kk = ceil(n / 2f)
        return if (n.toInt() % 2 == 1) mid - kk * lane else mid + kk * lane
    }

    private fun x(r: Float): Float {
        val i = r.toInt()
        return if (r == i.toFloat() && i in xs.indices) xs[i] else rows.at(r)
    }

    fun edges() = with(d) {
        val stroke = Stroke(width = 1.6.dp.toPx(), cap = StrokeCap.Round)
        for (edge in tree.edges) {
            val color = Color(inks.edge(tree, edge))
            for (s in Tree.segments(edge, tree.rows)) {
                val a = Offset(x(s.row1), y(s.lane1))
                val b = Offset(x(s.row2), y(s.lane2))
                if (a.x < -px.step && b.x < -px.step || a.x > view + px.step && b.x > view + px.step) continue
                if (s.curve && a.y != b.y) {
                    val xm = (a.x + b.x) / 2
                    drawPath(Path().apply { moveTo(a.x, a.y); cubicTo(xm, a.y, xm, b.y, b.x, b.y) }, color, style = stroke)
                } else {
                    drawLine(color, a, b, strokeWidth = stroke.width, cap = StrokeCap.Round)
                }
            }
        }
    }

    fun stems(laid: List<Laid>, top: Float, alpha: Float, dot: Float) = with(d) {
        for (l in laid) {
            val g = l.group
            val to = Offset(g.attach, top)
            for (row in g.rows.take(STEMS)) {
                val from = Offset(xs[row], y(tree.nodes[row].lane.toFloat()) + dot + 1f)
                val lead = row == g.rows[l.shown]
                val ink = Color(inks.node(tree, row)).copy(alpha = (if (lead) 0.55f else 0.25f) * alpha)
                val ym = (from.y + to.y) / 2
                drawPath(Path().apply { moveTo(from.x, from.y); cubicTo(from.x, ym, to.x, ym, to.x, to.y) }, ink, style = Stroke(1.dp.toPx()))
            }
        }
    }

    fun dots(shownRows: Set<Int>, e: Float, r: Float, hole: Color) = with(d) {
        for (row in 0 until tree.rows) {
            val at = Offset(xs[row], y(tree.nodes[row].lane.toFloat()))
            if (at.x < -r * 3 || at.x > view + r * 3) continue
            val ink = Color(inks.node(tree, row))
            // The dot whose card shows: larger, in a pale ring of its colour, apart from the tree.
            val lift = if (row in shownRows) e else 0f
            if (lift > 0f) drawCircle(ink.copy(alpha = 0.25f * lift), r * (1f + 1.2f * lift), at)
            drawCircle(ink, r * (1f + 0.3f * lift), at)
            if (tree.nodes[row].merge) drawCircle(hole, r * 0.45f, at)
        }
    }
}

/** One card under an open row: the commit its stack shows, its count top right and ⤢ bottom right. */
@Composable
private fun ChronoCard(
    repo: Repo,
    tree: Tree,
    inks: TreeInks,
    state: ChronoState,
    l: Laid,
    modifier: Modifier,
    w: Dp,
    h: Dp,
    zoom: (Double) -> Unit,
    open: () -> Unit,
) {
    val c = LocalColors.current
    val g = l.group
    val n = g.rows.size
    val lead = repo.commits[g.rows[0]].id
    val shape = RoundedCornerShape(8.dp)
    val plates = minOf(n - 1, PLATES)
    Box(modifier.size(w + PLATE * PLATES, h + PLATE * PLATES)) {
        for (p in plates downTo 1) {
            Box(
                Modifier.offset(PLATE * p, PLATE * p).size(w, h)
                    .background(c.surface, shape).border(1.dp, c.border, shape),
            )
        }
        val bg = c.bg
        Box(
            Modifier.size(w, h).clip(shape).background(c.bg).border(1.dp, c.border, shape)
                .clickable(enabled = n > 1) {
                    // Flips to the stack's next commit, round to the newest again.
                    val k = (l.shown + 1) % n
                    state.pick(lead, k, repo.commits[g.rows[k]].id)
                },
        ) {
            Column(
                Modifier.padding(start = 8.dp, end = 26.dp, top = 8.dp, bottom = 8.dp)
                    .drawWithContent {
                        drawContent()
                        // Fades where the message runs on past the card.
                        val f = 20.dp.toPx()
                        drawRect(Brush.verticalGradient(listOf(bg.copy(alpha = 0f), bg), startY = size.height - f, endY = size.height), Offset(0f, size.height - f), Size(size.width, f))
                    },
            ) {
                CommitBody(pick(repo, tree, g.rows[l.shown], inks), subject = true, small = true)
            }
            Column(
                Modifier.align(Alignment.TopEnd).padding(4.dp),
                horizontalAlignment = Alignment.End,
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                if (n > 1) {
                    // Its place in the stack; tapped, it zooms in on the stack.
                    Text(
                        "${l.shown + 1}/$n",
                        color = c.muted,
                        fontSize = 11.sp,
                        modifier = Modifier.clip(RoundedCornerShape(4.dp))
                            .background(c.border.copy(alpha = 0.5f))
                            .clickable { zoom(3.0) }
                            .padding(horizontal = 4.dp),
                    )
                }
            }
            if (n > 1) {
                // Bottom right, over the card's fade: opens the stack as a deck.
                Text(
                    "⤢",
                    color = c.text,
                    fontSize = 15.sp,
                    modifier = Modifier.align(Alignment.BottomEnd).padding(4.dp)
                        .clip(RoundedCornerShape(4.dp))
                        .background(c.border.copy(alpha = 0.5f))
                        .clickable(onClick = open)
                        .padding(horizontal = 6.dp, vertical = 1.dp),
                )
            }
        }
    }
}

/**
 * The time ruler over the rows while any is open, [strip] wide over the trees and running on
 * over their names: weekends shaded while days show, a tier of coarse labels (each held at the
 * left while its span is in view) and a tier of fine ticks, where the open rows' commits fall
 * along its foot, and now; beside it, the span in view, a tick's step and how many commits it
 * holds, and the layout (timeline or side by side, and how much a card holds) above it.
 */
@Composable
fun RulerBar(state: ChronoState, strip: Dp) {
    val c = LocalColors.current
    val t = state.rulerShown()
    if (t <= 0f) return
    val density = LocalDensity.current
    val measurer = rememberTextMeasurer(64)
    val times = state.rows.filter { it.value.open }.keys.mapNotNull { state.repos[it] }
        .flatMap { r -> r.commits.map { it.time } }.sorted()
    val scale = state.scale(state.frame)
    val h = (RULER + INFO + LAYOUTS) * t
    Column(Modifier.fillMaxWidth().height(h).clipToBounds().background(c.bg).graphicsLayer { alpha = t }) {
        val stripPx = with(density) { strip.toPx() }
        // What is in view: its span, a tick's step, and how many commits it holds.
        val fullPx = with(density) { LocalConfiguration.current.screenWidthDp.dp.toPx() }
        val from = scale.time(stripPx, 0f)
        val to = scale.time(stripPx, fullPx)
        val count = times.count { it >= from - 0.5 && it <= to + 0.5 }
        val what = when (val sl = scale.slots) {
            null -> "tick: " + TickUnit.of(scale.spp, with(density) { 64.dp.toPx() }).words()
            else -> "card: " + if (sl.level == Level.EACH) "each commit" else sl.level.label
        }
        // The layout, about the middle of the strip: a button toggles the timeline and side by
        // side, and side by side, how much each card holds.
        LayoutButtons(state, stripPx)
        Row(Modifier.fillMaxWidth().height(INFO).padding(horizontal = 10.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(spanWords(from, to, localOffset()), color = c.text, fontSize = 12.sp, fontWeight = FontWeight.SemiBold, maxLines = 1)
            Spacer(Modifier.width(10.dp))
            Text("$what · $count commit" + if (count == 1) "" else "s", color = c.muted, fontSize = 12.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        // The ruler itself under them, over the trees.
        Canvas(Modifier.fillMaxWidth().height(RULER).chronoGestures(state)) {
            ruler(this, measurer, scale, times, strip.toPx(), c)
        }
        Box(Modifier.fillMaxWidth().height(1.dp).background(c.border))
    }
}

/** The ruler's layout buttons: one toggles the timeline and side by side; side by side, how much each card holds. */
@Composable
private fun LayoutButtons(state: ChronoState, stripPx: Float) {
    val c = LocalColors.current
    Row(
        Modifier.fillMaxWidth().height(LAYOUTS).horizontalScroll(rememberScrollState()).padding(horizontal = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        val now = state.layout
        Text(
            if (now == null) "⏱ timeline" else "▥ side by side",
            color = c.text,
            fontSize = 13.sp,
            fontWeight = FontWeight.SemiBold,
            maxLines = 1,
            modifier = Modifier.clip(RoundedCornerShape(50))
                .border(1.dp, c.muted, RoundedCornerShape(50))
                .clickable { state.toggleSide(stripPx / 2) }
                .padding(horizontal = 10.dp, vertical = 4.dp),
        )
        if (now != null) {
            Spacer(Modifier.width(4.dp))
            Level.entries.forEach { level ->
                val on = level == now
                Text(
                    level.label,
                    color = if (on) c.text else c.muted,
                    fontSize = 13.sp,
                    fontWeight = if (on) FontWeight.SemiBold else FontWeight.Normal,
                    maxLines = 1,
                    modifier = Modifier.clip(RoundedCornerShape(50))
                        .background(if (on) c.text.copy(alpha = 0.1f) else Color.Transparent)
                        .clickable { state.side(level, stripPx / 2) }
                        .padding(horizontal = 8.dp, vertical = 4.dp),
                )
            }
        }
    }
}

private fun ruler(d: DrawScope, measurer: TextMeasurer, scale: gitstat.core.Scale, times: List<Long>, strip: Float, c: Colors) = with(d) {
    val pen = RulerPen(this, measurer, scale, strip, c.muted)
    val full = size.width
    val h = size.height
    clipRectSafe(full, h) {
        val slotted = scale.slotted()
        val tt = 1f - slotted
        if (tt > 0f) {
            pen.drawWeekends(tt)
            pen.drawTiers(tt)
        }
        // In slots: a tick at each, what it holds, and where the day (or month, or year) changes, its name held at the left.
        val slots = scale.slots ?: scale.was?.slots
        if (slots != null && slotted > 0f) pen.drawSlots(slots, slotted)
        pen.drawDensity(times)
        // Now, when it is in view.
        val x = pen.xOf(System.currentTimeMillis() / 1000.0)
        if (x in 0f..full) drawLine(Color(0xFF4493F8).copy(alpha = 0.7f), Offset(x, 0f), Offset(x, h), 1.5f)
    }
    drawLine(c.muted.copy(alpha = 0.2f), Offset(0f, h - 0.5f), Offset(full, h - 0.5f), 1f)
}

/** Draws the time ruler's parts in [d]: [strip] px over the trees, in [ink]. */
private class RulerPen(
    private val d: DrawScope,
    private val measurer: TextMeasurer,
    private val scale: gitstat.core.Scale,
    private val strip: Float,
    private val ink: Color,
) {
    private val full = d.size.width
    private val h = d.size.height
    private val offset = localOffset()
    private val unit = with(d) { TickUnit.of(scale.spp, 64.dp.toPx()) }
    private val from = scale.time(strip, 0f)
    private val to = scale.time(strip, full)
    private val small = TextStyle(color = ink.copy(alpha = 0.85f), fontSize = 10.5.sp)
    private val big = TextStyle(color = ink, fontSize = 11.sp, fontWeight = FontWeight.Bold)

    fun xOf(time: Double) = scale.x(strip, time)

    private fun px(dp: Float) = with(d) { dp.dp.toPx() }

    private fun text(s: String, style: TextStyle, x: Float, y: Float, max: Float = Float.POSITIVE_INFINITY) {
        if (max <= 4f) return
        val l = measurer.measure(s, style, maxLines = 1, overflow = TextOverflow.Ellipsis,
            constraints = if (max.isFinite()) Constraints(maxWidth = max.toInt()) else Constraints())
        d.drawText(l, topLeft = Offset(x, y))
    }

    /** Weekends, while a day is wide enough to see. */
    fun drawWeekends(tt: Float) {
        if (scale.spp * px(20f) >= 86_400.0) return
        val first = Math.floorDiv(from.toLong() + offset, 86_400L)
        val last = Math.floorDiv(ceil(to).toLong() + offset, 86_400L)
        for (day in first..minOf(last, first + 400)) {
            if (weekday(day) != 0 && weekday(day) != 6) continue
            val a = maxOf(xOf((day * 86_400 - offset).toDouble()), 0f)
            val b = minOf(xOf(((day + 1) * 86_400 - offset).toDouble()), full)
            if (b > a) d.drawRect(ink.copy(alpha = 0.07f * tt), Offset(a, 0f), Size(b - a, h))
        }
    }

    /** The coarse tier (a line at each, its label beside it, the one the view starts inside held at the left), then the fine one. */
    fun drawTiers(tt: Float) {
        val (fine, coarse) = tiers(unit, from, to, offset)
        val xs = coarse.map { xOf(it.first.toDouble()) }
        for ((i, tick) in coarse.withIndex()) {
            val x = xs[i]
            if (x in 0f..full) d.drawLine(ink.copy(alpha = 0.22f * tt), Offset(x, 0f), Offset(x, h), 1f)
            val next = xs.getOrElse(i + 1) { Float.POSITIVE_INFINITY }
            val at = minOf(maxOf(x + px(4f), px(4f)), next - px(4f) - px(90f))
            if (at > full || next < 0f) continue
            text(tick.second, big.copy(color = ink.copy(alpha = tt)), at, px(2f))
        }
        val foot = px(30f)
        for ((time, label) in fine) {
            val x = xOf(time.toDouble())
            if (x < -px(60f) || x > full) continue
            d.drawLine(ink.copy(alpha = 0.5f * tt), Offset(x, foot - px(4f)), Offset(x, foot), 1f)
            text(label, small.copy(color = ink.copy(alpha = 0.85f * tt)), x + px(3f), px(15f))
        }
    }

    /** In slots: a tick at each with what it holds, and where the day (or month, or year) changes, its name held at the left. */
    fun drawSlots(slots: gitstat.core.Slots, slotted: Float) {
        val half = (scale.slot / 2)
        var lastKey: Long? = null
        val spans = mutableListOf<Pair<Float, String>>()
        val foot = px(30f)
        for (start in slots.starts) {
            val x = xOf(start)
            if (x < -scale.slot || x > full + scale.slot) continue
            val (words, key, span) = slotWords(slots.level, start, offset)
            if (lastKey != key) {
                spans += (if (lastKey == null) -half else x - half) to span
                lastKey = key
            }
            d.drawLine(ink.copy(alpha = 0.5f * slotted), Offset(x, foot - px(5f)), Offset(x, foot), 1f)
            text(words, small.copy(color = ink.copy(alpha = 0.85f * slotted)), x + px(3f), px(15f), scale.slot - px(10f))
        }
        for ((i, sp) in spans.withIndex()) {
            if (sp.second.isEmpty()) continue
            val next = spans.getOrNull(i + 1)?.first ?: Float.POSITIVE_INFINITY
            if (next < 0f || sp.first > full) continue
            if (sp.first >= 0f) d.drawLine(ink.copy(alpha = 0.22f * slotted), Offset(sp.first, 0f), Offset(sp.first, h), 1f)
            val at = minOf(maxOf(sp.first + px(4f), px(4f)), next - px(4f) - px(120f))
            text(sp.second, big.copy(color = ink.copy(alpha = slotted)), at, px(2f))
        }
    }

    /** Where the commits fall: how many in each few px, as bars along its foot. */
    fun drawDensity(times: List<Long>) {
        val bin = px(3f)
        val n = ceil(full / bin).toInt().coerceAtLeast(1)
        val counts = IntArray(n)
        for (time in times) {
            if (time < from - 1 || time > to + 1) continue
            val x = xOf(time.toDouble())
            if (x >= 0f && x < full) counts[(x / bin).toInt().coerceAtMost(n - 1)]++
        }
        val most = (counts.maxOrNull() ?: 0).coerceAtLeast(1)
        val band = px(11f)
        val base = h - px(2f)
        for ((i, k) in counts.withIndex()) {
            if (k == 0) continue
            val tall = px(2f) + (band - px(2f)) * (ln(1f + k) / ln(1f + most))
            d.drawRect(ink.copy(alpha = 0.55f), Offset(i * bin, base - tall), Size(bin - 1f, tall))
        }
    }
}

private inline fun DrawScope.clipRectSafe(w: Float, h: Float, block: DrawScope.() -> Unit) {
    drawContext.canvas.save()
    drawContext.canvas.clipRect(0f, 0f, w, h)
    block()
    drawContext.canvas.restore()
}
