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
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChange
import androidx.compose.ui.input.pointer.util.VelocityTracker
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
/** An open stack's height. */
private val BIG_H = 340.dp
/** Stems drawn into one stack, at most. */
private const val STEMS = 8
/** The ruler's height, and its row of layouts under it. */
private val RULER = 46.dp
private val LAYOUTS = 34.dp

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
            // 0 undecided, 1 panning, 2 pinching, -1 the list's.
            var mode = 0
            var total = Offset.Zero
            var lastX = down.position.x
            val tracker = VelocityTracker()
            tracker.addPosition(down.uptimeMillis, down.position)
            val slop = viewConfiguration.touchSlop
            while (true) {
                val ev = awaitPointerEvent()
                val pressed = ev.changes.filter { it.pressed }
                if (pressed.isEmpty()) break
                if (pressed.size >= 2 && mode != -1) {
                    val c = ev.calculateCentroid(useCurrent = true)
                    if (mode != 2) {
                        mode = 2
                        state.pinchStart()
                    } else {
                        state.pinch(ev.calculateZoom(), c.x, ev.calculatePan().x)
                    }
                    lastX = c.x
                    ev.changes.forEach { it.consume() }
                    continue
                }
                if (mode == -1) continue
                if (mode == 2) {
                    // One finger left after a pinch: it waits for the rest.
                    ev.changes.forEach { it.consume() }
                    continue
                }
                val ch = pressed[0]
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
            when (mode) {
                1 -> {
                    val v = tracker.calculateVelocity().x
                    fling = scope.launch {
                        val start = state.pan
                        AnimationState(0f, v).animateDecay(decay) {
                            if (!state.panTo(start + value)) cancelAnimation()
                        }
                    }
                }
                2 -> state.pinchEnd(lastX)
            }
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
    val bigH: Float,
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
 * a dot puts its commit on top of its stack, a tap on a card flips to the stack's next commit,
 * a stack's count zooms in on it and its ⤢ opens it over the row. A double tap closes the row
 * the way it opened.
 */
@Composable
fun ChronoStrip(repo: Repo, tree: Tree, state: ChronoState, width: Dp, step: Dp, bandH: Dp, lanes: Int, lane: Dp, dot: Dp) {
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
            bigH = (BIG_H * k).toPx(),
        )
    }
    val right = px.right
    fun rowX(r: Float): Float {
        val even = right - px.pad - r * px.step
        if (e <= 0f) return even
        val n = repo.commits.size
        val ri = r.coerceAtLeast(0f).toInt()
        val at = when {
            ri < n -> scale.x(right, moments[ri])
            n > 0 -> scale.x(right, repo.commits.last().time.toDouble()) - px.step * (ri + 1 - n)
            else -> even
        }
        return even + (at - even) * e
    }
    val xs = FloatArray(tree.rows) { rowX(it.toFloat()) }
    val cards = Cards(px.cardW, px.gap, px.plate * PLATES, 10f * density.density)
    val dots = xs.withIndex().map { it.index to it.value }
    val laid = (if (scale.slots != null) slotGroups(dots, right, cards) else groups(dots, right, cards)).map { g ->
        val lead = repo.commits[g.rows[0]].id
        val chosen = g.rows.indexOfFirst { repo.commits[it].id == state.chosen }
        Laid(g, (state.picks[lead] ?: chosen.takeIf { it >= 0 } ?: 0).coerceIn(0, g.rows.size - 1))
    }
    val big = state.big?.takeIf { it.slug == repo.slug }
    val be = big?.morph?.shown(now)?.first ?: 0f
    val height = px.band + e * px.below + be * (px.bigH - px.cardH)
    val top = px.band + px.stem
    val shownRows = laid.map { it.group.rows[it.shown] }.toSet()
    val tapXs by rememberUpdatedState(xs)
    val tapLaid by rememberUpdatedState(laid)

    Box(
        Modifier.width(width)
            .height(with(density) { height.toDp() })
            .clipToBounds()
            .chronoGestures(state)
            .pointerInput(repo.slug) {
                detectTapGestures(
                    onDoubleTap = { state.toggle(repo.slug, open = false) },
                    onTap = { at ->
                        // On a dot: its commit goes on top of its stack.
                        if (at.y > px.band) return@detectTapGestures
                        val xs = tapXs
                        val r = xs.indices.minByOrNull { abs(xs[it] - at.x) } ?: return@detectTapGestures
                        if (abs(xs[r] - at.x) > 16.dp.toPx()) return@detectTapGestures
                        val l = tapLaid.firstOrNull { r in it.group.rows } ?: return@detectTapGestures
                        state.pick(repo.commits[l.group.rows[0]].id, l.group.rows.indexOf(r), repo.commits[r].id)
                    },
                )
            },
    ) {
        Canvas(Modifier.fillMaxSize()) {
            val mid = px.band / 2
            val laneP = lane.toPx()
            fun y(l: Float): Float {
                val n = l.coerceAtMost((lanes - 1).toFloat())
                val kk = ceil(n / 2f)
                return if (n.toInt() % 2 == 1) mid - kk * laneP else mid + kk * laneP
            }
            fun x(r: Float): Float {
                val i = r.toInt()
                return if (r == i.toFloat() && i in xs.indices) xs[i] else rowX(r)
            }
            val stroke = Stroke(width = 1.6.dp.toPx(), cap = StrokeCap.Round)
            for (edge in tree.edges) {
                val color = Color(inks.edge(tree, edge))
                for (s in Tree.segments(edge, tree.rows)) {
                    val a = Offset(x(s.row1), y(s.lane1))
                    val b = Offset(x(s.row2), y(s.lane2))
                    if (a.x < -px.step && b.x < -px.step || a.x > right + px.step && b.x > right + px.step) continue
                    if (s.curve && a.y != b.y) {
                        val xm = (a.x + b.x) / 2
                        drawPath(Path().apply { moveTo(a.x, a.y); cubicTo(xm, a.y, xm, b.y, b.x, b.y) }, color, style = stroke)
                    } else {
                        drawLine(color, a, b, strokeWidth = stroke.width, cap = StrokeCap.Round)
                    }
                }
            }
            // The stems from the dots down to their cards: a stack's dots all lead to its one card.
            if (e > 0f) {
                for (l in laid) {
                    val g = l.group
                    val alpha = e * (if (big != null && big.ids.firstOrNull() != repo.commits[g.rows[0]].id) 1f - be else 1f)
                    val to = Offset(g.attach, top)
                    for (row in g.rows.take(STEMS)) {
                        val from = Offset(xs[row], y(tree.nodes[row].lane.toFloat()) + dot.toPx() + 1f)
                        val lead = row == g.rows[l.shown]
                        val ink = Color(inks.node(tree, row)).copy(alpha = (if (lead) 0.55f else 0.25f) * alpha)
                        val ym = (from.y + to.y) / 2
                        drawPath(Path().apply { moveTo(from.x, from.y); cubicTo(from.x, ym, to.x, ym, to.x, to.y) }, ink, style = Stroke(1.dp.toPx()))
                    }
                }
            }
            val r = dot.toPx()
            for (row in 0 until tree.rows) {
                val at = Offset(xs[row], y(tree.nodes[row].lane.toFloat()))
                if (at.x < -r * 3 || at.x > right + r * 3) continue
                val ink = Color(inks.node(tree, row))
                // The dot whose card shows: larger, in a pale ring of its colour, apart from the tree.
                val lift = if (row in shownRows) e else 0f
                if (lift > 0f) drawCircle(ink.copy(alpha = 0.25f * lift), r * (1f + 1.2f * lift), at)
                drawCircle(ink, r * (1f + 0.3f * lift), at)
                if (tree.nodes[row].merge) drawCircle(c.bg, r * 0.45f, at)
            }
        }
        if (e > 0f) {
            for (l in laid) {
                val g = l.group
                val lead = repo.commits[g.rows[0]].id
                val isBig = big != null && big.ids.firstOrNull() == lead
                if (!isBig && (g.left >= right || g.left + px.cardW <= 0f)) continue
                val alpha = e * (if (big != null && !isBig) 1f - be else 1f)
                val ee = if (isBig) be else 0f
                val left = (if (isBig) big!!.left else g.left) * (1 - ee)
                val w = px.cardW + (right - px.plate * PLATES - px.cardW) * ee
                val h = px.cardH + (px.bigH - px.cardH) * ee
                ChronoCard(
                    repo, tree, inks, state, l, isBig, ee,
                    Modifier.offset { IntOffset(left.roundToInt(), top.roundToInt()) }
                        .graphicsLayer { this.alpha = alpha },
                    with(density) { w.toDp() }, with(density) { h.toDp() },
                ) { n -> state.zoom(n, g.attach) }
            }
        }
    }
}

/** One card under an open row: the commit its stack shows, its count and ⤢ in the corner; opened over the row, the whole stack. */
@Composable
private fun ChronoCard(
    repo: Repo,
    tree: Tree,
    inks: TreeInks,
    state: ChronoState,
    l: Laid,
    isBig: Boolean,
    ee: Float,
    modifier: Modifier,
    w: Dp,
    h: Dp,
    zoom: (Double) -> Unit,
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
        val scroll = rememberScrollState()
        val bg = c.bg
        Box(
            Modifier.size(w, h).clip(shape).background(c.bg).border(1.dp, if (isBig) c.muted else c.border, shape)
                .clickable(enabled = !isBig && n > 1) {
                    // Flips to the stack's next commit, round to the newest again.
                    val k = (l.shown + 1) % n
                    state.pick(lead, k, repo.commits[g.rows[k]].id)
                },
        ) {
            Column(
                Modifier.padding(start = 8.dp, end = 26.dp, top = 8.dp, bottom = 8.dp)
                    .then(if (isBig) Modifier.verticalScroll(scroll) else Modifier)
                    .drawWithContent {
                        drawContent()
                        // Fades where the message runs on past the card.
                        if (!isBig) {
                            val f = 20.dp.toPx()
                            drawRect(Brush.verticalGradient(listOf(bg.copy(alpha = 0f), bg), startY = size.height - f, endY = size.height), Offset(0f, size.height - f), Size(size.width, f))
                        }
                    },
            ) {
                if (isBig && ee > 0f) {
                    StackList(repo, tree, inks, state, l, lead)
                } else {
                    CommitBody(pick(repo, tree, g.rows[l.shown], inks), subject = true, small = true)
                }
            }
            Column(
                Modifier.align(Alignment.TopEnd).padding(4.dp),
                horizontalAlignment = Alignment.End,
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                if (n > 1 || isBig) {
                    Text(
                        if (isBig) "✕" else "⤢",
                        color = c.muted,
                        fontSize = 14.sp,
                        modifier = Modifier.clip(RoundedCornerShape(4.dp))
                            .clickable { state.toggleBig(repo.slug, g.rows.map { repo.commits[it].id }, g.left) }
                            .padding(horizontal = 4.dp),
                    )
                }
                if (n > 1 && !isBig) {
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
        }
    }
}

/** An opened stack: its commits newest first, the one it shows open in full, the rest a line each; a tap on one opens it. */
@Composable
private fun StackList(repo: Repo, tree: Tree, inks: TreeInks, state: ChronoState, l: Laid, lead: String) {
    val c = LocalColors.current
    val rows = l.group.rows
    Text(
        "${rows.size} commits · " + spanWords(
            repo.commits[rows.last()].time.toDouble(),
            repo.commits[rows.first()].time.toDouble(),
            localOffset(),
        ),
        color = c.muted,
        fontSize = 12.sp,
        modifier = Modifier.padding(bottom = 6.dp),
    )
    for ((k, row) in rows.withIndex()) {
        val commit = repo.commits[row]
        if (k == l.shown) {
            Box(Modifier.fillMaxWidth().padding(vertical = 4.dp)) {
                CommitBody(pick(repo, tree, row, inks), subject = true, small = true)
            }
        } else {
            Row(
                Modifier.fillMaxWidth().clickable { state.pick(lead, k, commit.id) }.padding(vertical = 5.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(commit.id.take(7), color = Color(inks.node(tree, row)), fontFamily = FontFamily.Monospace, fontSize = 12.sp)
                Spacer(Modifier.width(6.dp))
                Text(commit.subject, color = c.text, fontSize = 12.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                Spacer(Modifier.width(6.dp))
                Text(ago(commit.time * 1000), color = c.muted, fontSize = 11.sp, maxLines = 1)
            }
        }
    }
}

/**
 * The time ruler over the rows while any is open, [strip] wide over the trees and running on
 * over their names: weekends shaded while days show, a tier of coarse labels (each held at the
 * left while its span is in view) and a tier of fine ticks, where the open rows' commits fall
 * along its foot, and now; beside it, the span in view, a tick's step and how many commits it
 * holds. Under it, the layouts: in time, or a card for each commit, day, week, month or year.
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
    val h = (RULER + LAYOUTS) * t
    Column(Modifier.fillMaxWidth().height(h).clipToBounds().background(c.bg).graphicsLayer { alpha = t }) {
        Canvas(Modifier.fillMaxWidth().height(RULER).chronoGestures(state)) {
            ruler(this, measurer, scale, times, strip.toPx(), c)
        }
        // The layouts, about the middle of the strip.
        val stripPx = with(density) { strip.toPx() }
        Row(
            Modifier.fillMaxWidth().height(LAYOUTS).padding(horizontal = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            val now = state.layout
            (listOf<Level?>(null) + Level.entries).forEach { level ->
                val on = level == now
                Text(
                    level?.label ?: "time",
                    color = if (on) c.text else c.muted,
                    fontSize = 13.sp,
                    fontWeight = if (on) FontWeight.SemiBold else FontWeight.Normal,
                    modifier = Modifier.clip(RoundedCornerShape(50))
                        .background(if (on) c.text.copy(alpha = 0.1f) else Color.Transparent)
                        .clickable { state.layOut(level, stripPx / 2) }
                        .padding(horizontal = 9.dp, vertical = 4.dp),
                )
            }
        }
        Box(Modifier.fillMaxWidth().height(1.dp).background(c.border))
    }
}

private fun ruler(d: DrawScope, measurer: TextMeasurer, scale: gitstat.core.Scale, times: List<Long>, strip: Float, c: Colors) = with(d) {
    val full = size.width
    val h = size.height
    val ink = c.muted
    val offset = localOffset()
    val unit = TickUnit.of(scale.spp, 64.dp.toPx())
    val from = scale.time(strip, 0f)
    val to = scale.time(strip, strip)
    fun xOf(time: Double) = scale.x(strip, time)
    val small = TextStyle(color = ink.copy(alpha = 0.85f), fontSize = 10.5.sp)
    val big = TextStyle(color = ink, fontSize = 11.sp, fontWeight = FontWeight.Bold)
    fun text(s: String, style: TextStyle, x: Float, y: Float, max: Float = Float.POSITIVE_INFINITY) {
        if (max <= 4f) return
        val l = measurer.measure(s, style, maxLines = 1, overflow = TextOverflow.Ellipsis,
            constraints = if (max.isFinite()) Constraints(maxWidth = max.toInt()) else Constraints())
        drawText(l, topLeft = Offset(x, y))
    }
    clipRectSafe(strip, h) {
        val slotted = scale.slotted()
        val tt = 1f - slotted
        if (tt > 0f) {
            // Weekends, while a day is wide enough to see.
            if (scale.spp * 20.dp.toPx() < 86_400.0) {
                val first = Math.floorDiv(from.toLong() + offset, 86_400L)
                val last = Math.floorDiv(ceil(to).toLong() + offset, 86_400L)
                for (day in first..minOf(last, first + 400)) {
                    if (weekday(day) != 0 && weekday(day) != 6) continue
                    val a = maxOf(xOf((day * 86_400 - offset).toDouble()), 0f)
                    val b = minOf(xOf(((day + 1) * 86_400 - offset).toDouble()), strip)
                    if (b > a) drawRect(ink.copy(alpha = 0.07f * tt), Offset(a, 0f), Size(b - a, h))
                }
            }
            val (fine, coarse) = tiers(unit, from, to, offset)
            // The coarse tier: a line at each, its label beside it, the one the view starts inside held at the left.
            val xs = coarse.map { xOf(it.first.toDouble()) }
            for ((i, tick) in coarse.withIndex()) {
                val x = xs[i]
                if (x in 0f..strip) drawLine(ink.copy(alpha = 0.22f * tt), Offset(x, 0f), Offset(x, h), 1f)
                val next = xs.getOrElse(i + 1) { Float.POSITIVE_INFINITY }
                val at = minOf(maxOf(x + 4.dp.toPx(), 4.dp.toPx()), next - 4.dp.toPx() - 90.dp.toPx())
                if (at > strip || next < 0f) continue
                text(tick.second, big.copy(color = ink.copy(alpha = tt)), at, 2.dp.toPx())
            }
            val foot = 30.dp.toPx()
            for ((time, label) in fine) {
                val x = xOf(time.toDouble())
                if (x < -60.dp.toPx() || x > strip) continue
                drawLine(ink.copy(alpha = 0.5f * tt), Offset(x, foot - 4.dp.toPx()), Offset(x, foot), 1f)
                text(label, small.copy(color = ink.copy(alpha = 0.85f * tt)), x + 3.dp.toPx(), 15.dp.toPx())
            }
        }
        // In slots: a tick at each, what it holds, and where the day (or month, or year) changes, its name held at the left.
        val slots = scale.slots ?: scale.was?.slots
        if (slots != null && slotted > 0f) {
            val half = (scale.slot / 2)
            var lastKey: Long? = null
            val spans = mutableListOf<Pair<Float, String>>()
            val foot = 30.dp.toPx()
            for (start in slots.starts) {
                val x = xOf(start)
                if (x < -scale.slot || x > strip + scale.slot) continue
                val (words, key, span) = slotWords(slots.level, start, offset)
                if (lastKey != key) {
                    spans += (if (lastKey == null) -half else x - half) to span
                    lastKey = key
                }
                drawLine(ink.copy(alpha = 0.5f * slotted), Offset(x, foot - 5.dp.toPx()), Offset(x, foot), 1f)
                text(words, small.copy(color = ink.copy(alpha = 0.85f * slotted)), x + 3.dp.toPx(), 15.dp.toPx(), scale.slot - 10.dp.toPx())
            }
            for ((i, sp) in spans.withIndex()) {
                if (sp.second.isEmpty()) continue
                val next = spans.getOrNull(i + 1)?.first ?: Float.POSITIVE_INFINITY
                if (next < 0f || sp.first > strip) continue
                if (sp.first >= 0f) drawLine(ink.copy(alpha = 0.22f * slotted), Offset(sp.first, 0f), Offset(sp.first, h), 1f)
                val at = minOf(maxOf(sp.first + 4.dp.toPx(), 4.dp.toPx()), next - 4.dp.toPx() - 120.dp.toPx())
                text(sp.second, big.copy(color = ink.copy(alpha = slotted)), at, 2.dp.toPx())
            }
        }
        // Where the commits fall: how many in each few px, as bars along its foot.
        val bin = 3.dp.toPx()
        val n = ceil(strip / bin).toInt().coerceAtLeast(1)
        val counts = IntArray(n)
        for (time in times) {
            if (time < from - 1 || time > to + 1) continue
            val x = xOf(time.toDouble())
            if (x >= 0f && x < strip) counts[(x / bin).toInt().coerceAtMost(n - 1)]++
        }
        val most = (counts.maxOrNull() ?: 0).coerceAtLeast(1)
        val band = 11.dp.toPx()
        val base = h - 2.dp.toPx()
        for ((i, k) in counts.withIndex()) {
            if (k == 0) continue
            val tall = 2.dp.toPx() + (band - 2.dp.toPx()) * (ln(1f + k) / ln(1f + most))
            drawRect(ink.copy(alpha = 0.55f), Offset(i * bin, base - tall), Size(bin - 1f, tall))
        }
        // Now, when it is in view.
        val x = xOf(System.currentTimeMillis() / 1000.0)
        if (x in 0f..strip) drawLine(Color(0xFF4493F8).copy(alpha = 0.7f), Offset(x, 0f), Offset(x, h), 1.5f)
    }
    drawLine(ink.copy(alpha = 0.2f), Offset(0f, h - 0.5f), Offset(full, h - 0.5f), 1f)
    // Over the names: what is in view.
    if (full - strip > 40.dp.toPx()) {
        drawLine(ink.copy(alpha = 0.2f), Offset(strip, 0f), Offset(strip, h), 1f)
        val count = times.count { it >= from - 0.5 && it <= to + 0.5 }
        val max = full - strip - 16.dp.toPx()
        text(spanWords(from, to, offset), big, strip + 8.dp.toPx(), 4.dp.toPx(), max)
        val what = when (val s = scale.slots) {
            null -> "tick: " + unit.words()
            else -> "card: " + if (s.level == Level.EACH) "each commit" else s.level.label
        }
        text("$what · $count commit" + if (count == 1) "" else "s", small, strip + 8.dp.toPx(), 22.dp.toPx(), max)
    }
}

private inline fun DrawScope.clipRectSafe(w: Float, h: Float, block: DrawScope.() -> Unit) {
    drawContext.canvas.save()
    drawContext.canvas.clipRect(0f, 0f, w, h)
    block()
    drawContext.canvas.restore()
}
