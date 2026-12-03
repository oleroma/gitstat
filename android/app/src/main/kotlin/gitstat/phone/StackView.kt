package gitstat.phone

import androidx.activity.compose.BackHandler
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import gitstat.core.spanWords
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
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
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.key
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.wrapContentHeight
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.zIndex
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import gitstat.core.CommitDetail
import gitstat.core.Level
import gitstat.core.Repo
import gitstat.core.Tree
import gitstat.core.moment
import gitstat.core.slotWords
import kotlin.math.roundToInt

/** A folded commit's line in a stack's deck, and the gap between its items. */
private val LINE = 26.dp
private val ITEM_GAP = 4.dp
/** How many commits show at least above and below the open card. */
private const val AROUND = 3
/** Px of drag that flip a stack by one commit. */
private val FLIP = 36.dp

/**
 * The stack view: a card's ⤢ opens its stack over the whole list, the full width of the screen,
 * as a deck like the PC's: the commit picked in front, open to its card with its change drawn
 * as blocks and its size beside the stack's biggest; the rest set back behind it, further and
 * fainter the farther they are from it, their lines still readable. The open card's top stays
 * put, three lines above it and at least three below (a long card is cut there, and a tap on it
 * dives into the commit on its own). Dragging up or down flips through the stack (it never
 * scrolls past the view); swiping sideways goes to the row's
 * next card, older to the left, as the vertical view pages through repos. ✕, back, or a tap
 * beside it shuts it.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun StackView(state: ChronoState, trees: Map<String, Tree>, width: Dp) {
    val big = state.big ?: return
    val (e, _) = big.morph.shown(state.frame)
    if (e <= 0f) return
    val repo = state.repos[big.slug] ?: return
    val tree = trees[big.slug] ?: return
    if (big.piles.isEmpty()) return
    val c = LocalColors.current
    val dark = isSystemInDarkTheme()
    val inks = remember(dark) { TreeInks(dark) }
    BackHandler(enabled = big.morph.open) { state.shutBig() }
    // The commit dived into from the open card, and the last one, shown while it fades out.
    var focus by remember(big.slug, big.start) { mutableStateOf<Int?>(null) }
    var lastFocus by remember(big.slug, big.start) { mutableStateOf<Int?>(null) }
    LaunchedEffect(focus) { if (focus != null) lastFocus = focus }
    val level = state.layout
    val offset = localOffset()
    fun title(ids: List<String>): String {
        val rows = ids.mapNotNull { id -> repo.commits.indexOfFirst { it.id == id }.takeIf { it >= 0 } }
        if (rows.isEmpty()) return repo.name
        if (level != null && level != Level.EACH) {
            return repo.name + " · " + slotWords(level, level.start(moment(repo.commits, rows[0]), offset), offset).first
        }
        return repo.name + " · " + spanWords(repo.commits[rows.last()].time.toDouble(), repo.commits[rows.first()].time.toDouble(), offset)
    }
    // A new opening starts at its own stack.
    val pager = key(big.slug, big.start, big.piles.size) {
        rememberPagerState(initialPage = big.start.coerceIn(0, big.piles.size - 1)) { big.piles.size }
    }
    Box(
        Modifier.fillMaxSize()
            .graphicsLayer { alpha = e }
            .background(c.surface)
            .pointerInput(Unit) { detectTapGestures { state.shutBig() } },
    ) {
        HorizontalPager(
            state = pager,
            modifier = Modifier.fillMaxSize(),
            contentPadding = PaddingValues(horizontal = 10.dp),
            pageSpacing = 8.dp,
            key = { big.piles[it].ids.first() },
        ) { page ->
            val pile = big.piles[page]
            StackColumn(
                repo, tree, inks, state, pile, main = true,
                "${title(pile.ids)}  ${page + 1}/${big.piles.size}",
                Modifier.fillMaxSize().padding(vertical = 8.dp)
                    .graphicsLayer { translationY = 12.dp.toPx() * (1 - e) },
                onFocus = { focus = it },
            )
        }
        // The commit dived into, over the stack; back returns to the stack first.
        val shownFocus = focus ?: lastFocus
        val fe by animateFloatAsState(if (focus != null) 1f else 0f, tween(200, easing = FastOutSlowInEasing), label = "focus")
        if (shownFocus != null && fe > 0f) FocusView(repo, tree, inks, shownFocus, fe) { focus = null }
    }
    BackHandler(enabled = focus != null) { focus = null }
}

@Composable
private fun StackColumn(
    repo: Repo,
    tree: Tree,
    inks: TreeInks,
    state: ChronoState,
    pile: Pile,
    main: Boolean,
    title: String,
    modifier: Modifier,
    onFocus: (Int) -> Unit,
) {
    val c = LocalColors.current
    val density = LocalDensity.current
    val haptics = LocalHapticFeedback.current
    val rows = pile.ids.mapNotNull { id -> repo.commits.indexOfFirst { it.id == id }.takeIf { it >= 0 } }
    if (rows.isEmpty()) return
    val n = rows.size
    val lead = pile.ids.first()
    val chosen = rows.indexOfFirst { repo.commits[it].id == state.chosen }
    val pick = (state.picks[lead] ?: chosen.takeIf { it >= 0 } ?: 0).coerceIn(0, n - 1)
    val details = rows.map { r -> key(repo.commits[r].id) { Details.of(repo, repo.commits[r].id)?.getOrNull() } }
    val biggest = details.maxOfOrNull { d -> (d?.additions ?: 0) + (d?.deletions ?: 0) } ?: 0
    val line = LINE * maxOf(1f, density.fontScale)
    val step = with(density) { (line + ITEM_GAP).toPx() }
    val flipTo by rememberUpdatedState { k: Int ->
        val to = k.coerceIn(0, n - 1)
        if (to != pick) {
            haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove)
            state.pick(lead, to, repo.commits[rows[to]].id)
        }
    }
    val current by rememberUpdatedState(pick)
    Column(
        modifier.clip(RoundedCornerShape(10.dp))
            .background(c.bg)
            .border(1.dp, c.border, RoundedCornerShape(10.dp))
            // Taps on it are its own, not the view's that shut it.
            .pointerInput(Unit) { detectTapGestures { } },
    ) {
        Row(
            Modifier.fillMaxWidth().height(32.dp).padding(start = 10.dp, end = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                "$title · $n commit" + if (n == 1) "" else "s",
                color = c.muted,
                fontSize = 12.sp,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            if (main) {
                Text(
                    "✕",
                    color = c.muted,
                    fontSize = 15.sp,
                    modifier = Modifier.clip(RoundedCornerShape(4.dp)).clickable { state.shutBig() }.padding(horizontal = 8.dp, vertical = 4.dp),
                )
            }
        }
        if (n > 1) {
            // Where in time each of its commits is, between its oldest and its newest, newest at the right: the one picked lit.
            val times = rows.map { repo.commits[it].time to Color(inks.node(tree, it)) }
            Canvas(Modifier.fillMaxWidth().height(12.dp).padding(horizontal = 10.dp)) {
                val lo = times.minOf { it.first }
                val hi = times.maxOf { it.first }
                val y = size.height / 2
                drawLine(c.muted.copy(alpha = 0.35f), Offset(0f, y), Offset(size.width, y), 1.dp.toPx())
                for ((k, t) in times.withIndex()) {
                    val at = if (hi > lo) (hi - t.first).toFloat() / (hi - lo) else 0f
                    drawCircle(t.second, (if (k == pick) 4.dp else 2.5.dp).toPx(), Offset(size.width * (1 - at), y))
                }
            }
            Spacer(Modifier.height(4.dp))
        }
        BoxWithConstraints(
            Modifier.fillMaxWidth().weight(1f).clipToBounds()
                .pointerInput(lead) {
                    // Up or down, the deck flips: a commit for each FLIP of drag, older up.
                    var gathered = 0f
                    detectVerticalDragGestures(onDragStart = { gathered = 0f }) { change, dy ->
                        change.consume()
                        gathered += dy
                        val notch = FLIP.toPx()
                        var k = current
                        while (gathered <= -notch) { k++; gathered += notch }
                        while (gathered >= notch) { k--; gathered -= notch }
                        flipTo(k)
                    }
                },
        ) {
            // The open card's top never moves: three lines above it, and it stops short of the
            // bottom by three more, so at least three commits show each side of it.
            val h = constraints.maxHeight.toFloat()
            val gap = with(density) { ITEM_GAP.toPx() }
            val top = AROUND * step + gap
            val cap = (h - top - AROUND * step - gap).coerceAtLeast(2 * step)
            var measured by remember(lead) { mutableFloatStateOf(cap) }
            val shown = minOf(measured, cap)
            fun target(k: Int): Float = when {
                k < pick -> top - (pick - k) * step
                k == pick -> top
                else -> top + shown + gap + (k - pick - 1) * step
            }
            // The lines that fit below, and one more each side to glide in and out.
            val below = ((h - top - shown) / step).toInt() + 1
            val from = (pick - AROUND - 1).coerceAtLeast(0)
            val to = (pick + below).coerceAtMost(n - 1)
            for (k in from..to) {
                val row = rows[k]
                val commit = repo.commits[row]
                key(commit.id) {
                    val y by animateFloatAsState(target(k), tween(180, easing = FastOutSlowInEasing), label = "deck")
                    val color = Color(inks.node(tree, row))
                    Box(
                        Modifier.zIndex(if (k == pick) 1f else 0f).fillMaxWidth().padding(horizontal = 6.dp)
                            .offset { IntOffset(0, y.roundToInt()) },
                    ) {
                        if (k == pick) {
                            val d = details[k]
                            val changed = (d?.additions ?: 0) + (d?.deletions ?: 0)
                            val shape = RoundedCornerShape(8.dp)
                            var natural by remember { mutableFloatStateOf(0f) }
                            val cut = natural > cap + 0.5f
                            Box(
                                Modifier.fillMaxWidth()
                                    .shadow(4.dp, shape)
                                    .heightIn(max = with(density) { cap.toDp() })
                                    .background(c.bg, shape)
                                    .border(1.dp, color.copy(alpha = 0.7f), shape)
                                    .clip(shape)
                                    .onSizeChanged { measured = it.height.toFloat() }
                                    // A tap on it dives into the commit on its own, whole.
                                    .clickable { onFocus(row) },
                            ) {
                                Column(
                                    Modifier.fillMaxWidth()
                                        .wrapContentHeight(align = Alignment.Top, unbounded = true)
                                        .onSizeChanged { natural = it.height.toFloat() }
                                        .padding(8.dp),
                                    verticalArrangement = Arrangement.spacedBy(4.dp),
                                ) {
                                    // How big a change it is, at a glance: blocks, and its size beside the stack's biggest.
                                    Row(verticalAlignment = Alignment.CenterVertically) {
                                        DiffBlocks(d, 10, 8.dp)
                                        Spacer(Modifier.width(8.dp))
                                        Text(d?.files?.let { "$it file" + if (it == 1) "" else "s" } ?: "", color = c.muted, fontSize = 11.sp)
                                    }
                                    if (n > 1) {
                                        val share = if (biggest > 0) (changed.toFloat() / biggest).coerceIn(0.02f, 1f) else 0.02f
                                        Box(Modifier.fillMaxWidth().height(3.dp).background(c.border, CircleShape)) {
                                            Box(Modifier.fillMaxWidth(share).height(3.dp).background(color, CircleShape))
                                        }
                                    }
                                    CommitBody(pick(repo, tree, row, inks), subject = true, small = true)
                                }
                                if (cut) {
                                    // Too long for the deck: it fades out, and a tap shows it whole.
                                    Box(
                                        Modifier.align(Alignment.BottomCenter).fillMaxWidth().height(40.dp)
                                            .background(Brush.verticalGradient(listOf(c.bg.copy(alpha = 0f), c.bg))),
                                        contentAlignment = Alignment.BottomEnd,
                                    ) {
                                        Text("tap for all of it", color = c.muted, fontSize = 11.sp, modifier = Modifier.padding(8.dp))
                                    }
                                }
                            }
                        } else {
                            // Set back behind the front card: further and fainter the farther it is from it.
                            val far = kotlin.math.abs(k - pick).toFloat()
                            val inset = (4.dp * far).coerceAtMost(16.dp)
                            Row(
                                Modifier.padding(horizontal = inset).fillMaxWidth().height(line)
                                    .graphicsLayer { alpha = (1f - 0.14f * far).coerceAtLeast(0.4f) }
                                    .clip(RoundedCornerShape(6.dp))
                                    .background(c.bg)
                                    .border(1.dp, c.border, RoundedCornerShape(6.dp))
                                    .clickable { flipTo(k) }
                                    .padding(horizontal = 8.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Box(Modifier.size(7.dp).background(color, CircleShape))
                                Spacer(Modifier.width(6.dp))
                                Text(commit.subject, color = c.text, fontSize = 12.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                                Spacer(Modifier.width(4.dp))
                                DiffBlocks(details[k], 5, 5.dp)
                                Spacer(Modifier.width(4.dp))
                                Text(ago(commit.time * 1000), color = c.muted, fontSize = 11.sp, maxLines = 1)
                            }
                        }
                    }
                }
            }
        }
    }
}

/**
 * A commit on its own, the stack view's open card dived into: its whole message, size and
 * links over the whole screen, scrolling when long. Back or ✕ returns to the stack. The widget's
 * commits open in it too (CommitActivity).
 */
@Composable
fun FocusView(repo: Repo, tree: Tree, inks: TreeInks, row: Int, e: Float, onClose: () -> Unit) {
    val c = LocalColors.current
    val commit = repo.commits.getOrNull(row) ?: return
    val d = key(commit.id) { Details.of(repo, commit.id)?.getOrNull() }
    val color = Color(inks.node(tree, row))
    Column(
        Modifier.fillMaxSize()
            .graphicsLayer { alpha = e; translationY = 16.dp.toPx() * (1 - e) }
            .background(c.surface)
            .pointerInput(Unit) { detectTapGestures { } }
            .padding(horizontal = 10.dp, vertical = 8.dp),
    ) {
        Row(Modifier.fillMaxWidth().height(32.dp).padding(start = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(9.dp).background(color, CircleShape))
            Spacer(Modifier.width(8.dp))
            Text(repo.name, color = c.muted, fontSize = 12.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
            Text(
                "✕",
                color = c.muted,
                fontSize = 15.sp,
                modifier = Modifier.clip(RoundedCornerShape(4.dp)).clickable { onClose() }.padding(horizontal = 8.dp, vertical = 4.dp),
            )
        }
        Column(
            Modifier.fillMaxWidth().weight(1f)
                .clip(RoundedCornerShape(10.dp))
                .background(c.bg)
                .border(1.dp, color.copy(alpha = 0.7f), RoundedCornerShape(10.dp))
                .verticalScroll(rememberScrollState())
                .padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                DiffBlocks(d, 10, 10.dp)
                Spacer(Modifier.width(8.dp))
                Text(d?.files?.let { "$it file" + if (it == 1) "" else "s" } ?: "", color = c.muted, fontSize = 12.sp)
            }
            CommitBody(pick(repo, tree, row, inks), subject = true)
        }
    }
}

/** A commit's lines added and removed as [n] blocks [size] square, as GitHub shows them: green added, red removed, grey for the rest of a small change. */
@Composable
fun DiffBlocks(d: CommitDetail?, n: Int, size: Dp) {
    val c = LocalColors.current
    val added = d?.additions ?: 0
    val removed = d?.deletions ?: 0
    val total = added + removed
    val filled = if (total > 0) kotlin.math.ceil(n * minOf(total / 50f, 1f)).toInt().coerceAtLeast(1) else 0
    val green = if (total > 0) Math.round(added.toFloat() / total * filled) else 0
    Row(horizontalArrangement = Arrangement.spacedBy(1.dp)) {
        for (i in 0 until n) {
            val color = when {
                i < green -> c.green
                i < filled -> c.red
                else -> c.border
            }
            Box(Modifier.size(size).background(color, RoundedCornerShape(1.dp)))
        }
    }
}
