package gitstat.phone

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.ScrollState
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.runtime.rememberCoroutineScope
import kotlinx.coroutines.launch
import gitstat.core.Ink
import gitstat.core.Repo
import gitstat.core.Snapshot
import gitstat.core.Tree
import gitstat.core.tree

/** Strip geometry, as the PC's panel draws its strips (src/timeline.rs), a little larger for touch. */
private val STEP = 20.dp
private val STRIP_LANE = 7.dp
private val STRIP_DOT = 4.5.dp
private val STRIP_H = 52.dp
private val NAME_W = 116.dp
/** Between the tree and the name, and the margin at the screen's edges. */
private val GAP = 8.dp
private val EDGE = 12.dp
private const val STRIP_LANES = 5

/** What a commit card needs, picked from a tree. */
data class Picked(
    val repo: Repo,
    val commit: gitstat.core.Commit,
    /** Branches whose tip it is. */
    val refs: List<String>,
    /** Its dot's colour. */
    val color: Int,
    /** What its colour says, as on the PC card: "on the default branch", "merged", "PR open"… */
    val what: String,
)

/** The [Picked] for [row] of [repo]'s [tree]. */
fun pick(repo: Repo, tree: Tree, row: Int, inks: TreeInks): Picked {
    val commit = repo.commits[row]
    val refs = buildList {
        if (repo.defaultTip == commit.id) add(repo.defaultBranch)
        repo.branches.filter { it.tip == commit.id }.forEach { add(it.name) }
    }
    val what = when (tree.inkOf(row)) {
        Ink.TRUNK -> "on the default branch"
        Ink.MERGED -> "merged"
        Ink.PR_OPEN -> "PR open"
        Ink.PR_DRAFT -> "PR draft"
        Ink.BRANCH -> if (repo.branches.any { it.tip == commit.id && it.hanging }) "not merged" else ""
    }
    return Picked(repo, commit, refs, inks.node(tree, row), what)
}

/**
 * The horizontal view, like gitstat's panel on the PC: a row per repo, red ones first, each
 * with its icon and name and its tree as a strip, newest commit at the right. The list scrolls
 * down; each strip scrolls sideways through its own history. Tapping a repo's name calls
 * [onRepo] (its page in the vertical view); a long press opens it on GitHub. The repo
 * [highlight] names is lit; scrolling a strip or tapping a commit lights that repo
 * ([onHighlight]). With [jump], the list starts scrolled to the lit repo.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun RowsView(
    snap: Snapshot,
    top: @Composable () -> Unit,
    highlight: String?,
    jump: Boolean,
    onHighlight: (String) -> Unit,
    onRepo: (Repo) -> Unit,
    chrono: ChronoState,
    /** A repo's name was held: its menu. */
    onMenu: (Repo) -> Unit = {},
) {
    val c = LocalColors.current
    val scope = rememberCoroutineScope()
    val repos = remember(snap) { snap.sorted() }
    val trees = rememberTrees(repos)
    val prs = remember(snap) { snap.prsInOrder() }
    chrono.repos = repos.associateBy { it.slug }
    ChronoTicker(chrono)
    val list = rememberLazyListState()
    LaunchedEffect(jump, highlight) {
        val i = repos.indexOfFirst { it.slug == highlight }
        // Item 0 is the header, so item i is the row above the lit one: it stays in sight too.
        if (jump && i >= 0) list.animateScrollToItem(i)
    }
    BoxWithConstraints(Modifier.fillMaxSize()) {
    val screenW = maxWidth
    val stripW = (screenW - NAME_W - GAP - EDGE).coerceAtLeast(0.dp)
    val density = LocalDensity.current
    chrono.right = with(density) { stripW.toPx() }
    chrono.pad = with(density) { (STEP / 2).toPx() }
    chrono.slot = slotPx()
    LazyColumn(Modifier.fillMaxSize(), state = list, contentPadding = PaddingValues(bottom = 24.dp)) {
        item { top() }
        // The time ruler every open row shares, held at the top while any row is open.
        stickyHeader(key = "ruler") { RulerBar(chrono, stripW) }
        items(repos, key = { it.slug }) { repo ->
            // As on the PC's panel: the tree on the left running back into history, the
            // newest commit next to the repo's icon and name on the right, icons in a column.
            val lit = repo.slug == highlight
            val tree = trees.getValue(repo.slug)
            // One scroller per row: the tree running back into history on the left, the
            // newest commit next to the repo's icon and name, and past them its info. It rests
            // with the name at the right edge; pushed past the newest commit, it snaps with the
            // icon at the left edge and the info filling the rest of the screen.
            BoxWithConstraints(
                Modifier.fillMaxWidth()
                    .background(if (lit) c.of(repo.health).copy(alpha = 0.14f) else Color.Transparent),
            ) {
                val w = maxWidth
                val view = (w - NAME_W - GAP - EDGE).coerceAtLeast(0.dp)
                // Opened into its chronology, the strip is the view's width and pans in time instead.
                val timed = chrono.rows.containsKey(repo.slug)
                val treeW = if (timed) view else maxOf(view, STEP * (tree.rows + 1))
                val infoW = (w - NAME_W - EDGE).coerceAtLeast(0.dp)
                val density = LocalDensity.current
                // The strip scrolls from its right end, the info panel's: so older history read
                // onto its left end lengthens it without moving what's on screen. At rest the
                // name sits at the screen's right edge margin; with the info in view, the icon at its left.
                val infoPx = with(density) { infoW.roundToPx() }
                val edgePx = with(density) { EDGE.roundToPx() }
                val rest = infoPx - edgePx
                val info = (with(density) { NAME_W.roundToPx() } + infoPx + edgePx - constraints.maxWidth).coerceAtLeast(0)
                val scroll = remember(rest, info) { ScrollState(rest) }
                val fling = peekFling(scroll, rest, info, historyBelow = false)
                val context = androidx.compose.ui.platform.LocalContext.current
                val ahead = with(density) { MORE_AHEAD.roundToPx() }
                LaunchedEffect(repo.slug, timed) {
                    if (!timed) {
                        androidx.compose.runtime.snapshotFlow { scroll.maxValue - scroll.value < ahead }
                            .collect { near -> if (near) Hub.more(context, repo.slug) }
                    }
                }
                LaunchedEffect(scroll.isScrollInProgress) { if (scroll.isScrollInProgress) onHighlight(repo.slug) }
                // Opens its chronology: from where the strip rests, as the PC's panel glides home first.
                val openChrono: (String?) -> Unit = { id ->
                    onHighlight(repo.slug)
                    scope.launch {
                        if (scroll.value != rest) scroll.animateScrollTo(rest)
                        if (id != null) chrono.chosen = id
                        chrono.toggle(repo.slug, open = true)
                    }
                }
                // The repo's icon, name and state, beside its newest commit.
                val label: @Composable () -> Unit = {
                Column(
                    Modifier.width(NAME_W)
                        .height(STRIP_H)
                        .combinedClickable(onLongClick = { onMenu(repo) }) { onRepo(repo) }
                        .padding(vertical = 6.dp),
                    verticalArrangement = Arrangement.Center,
                ) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        RepoMark(repo, 20.dp)
                        Spacer(Modifier.width(6.dp))
                        Text(
                            repo.name,
                            color = c.text,
                            fontSize = 14.sp,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f, fill = false),
                        )
                    }
                    val n = repo.hanging.size
                    // Cloned on the phone, its local state, as the PC's panel shows; else its branches.
                    val (local, cloning) = rememberLocal(repo.slug)
                    Text(
                        when {
                            cloning -> "cloning…"
                            local != null -> local.line()
                            repo.problem != null -> "couldn't read"
                            n > 0 -> "$n not merged"
                            else -> "all merged"
                        },
                        color = if (local != null && !cloning) toneColor(local.tone) else if (n > 0) c.red else c.muted,
                        overflow = TextOverflow.Ellipsis,
                        fontSize = 11.sp,
                        maxLines = 1,
                        // Under the name, past the icon.
                        modifier = Modifier.padding(start = 26.dp),
                    )
                }
                }
                if (timed) {
                    // Open, the strip runs the whole width and pans in time; the name rides just
                    // past the newest commit, so it always marks where the timeline begins.
                    ChronoStrip(repo, tree, chrono, treeW, w, STEP, STRIP_H, STRIP_LANES, STRIP_LANE, STRIP_DOT, GAP, label)
                } else {
                    Row(
                        Modifier.horizontalScroll(scroll, flingBehavior = fling, reverseScrolling = true),
                        verticalAlignment = Alignment.Top,
                    ) {
                        StripCanvas(repo, tree, treeW) { openChrono(it.commit.id) }
                        Spacer(Modifier.width(GAP))
                        label()
                        RepoFacts(
                            repo,
                            snap.login,
                            compact = true,
                            // Starts past the screen's edge margin, so none of it shows while the row rests.
                            modifier = Modifier.width(infoW).padding(start = EDGE + 8.dp, end = EDGE),
                        )
                    }
                }
            }
            Box(Modifier.fillMaxWidth().padding(end = 12.dp).height(1.dp).background(c.border))
        }
        // The open pull requests under the repos, most pressing first, as on the PC's panel.
        if (prs.isNotEmpty()) {
            item(key = "prs") { PrsHeading(prs.size) }
            items(prs, key = { (r, p) -> "pr:${r.slug}#${p.number}" }) { (r, p) -> PrRow(r, p, snap.login) }
        }
    }
    // An open stack, over the whole list.
    StackView(chrono, trees, screenW)
    }
}

/** [repo]'s tree as a strip [width] wide, newest commit at the right end. */
@Composable
private fun StripCanvas(repo: Repo, tree: Tree, width: Dp, onCommit: (Picked) -> Unit) {
    val dark = isSystemInDarkTheme()
    val inks = remember(dark) { TreeInks(dark) }
    val c = LocalColors.current
    val sel = LocalTouch.current.selected?.takeIf { it.first == repo.slug }?.second
    val selRow = repo.commits.indexOfFirst { it.id == sel }
    Canvas(
        Modifier.width(width).height(STRIP_H).commitTouches(
            repo,
            rowAt = { at, size ->
                val right = size.width - STEP.toPx() / 2
                Math.round((right - at.x) / STEP.toPx()).takeIf { it in 0 until tree.rows }
            },
            pick = { pick(repo, tree, it, inks) },
            onCommit = onCommit,
        ),
    ) {
        val step = STEP.toPx()
        val lane = STRIP_LANE.toPx()
        val right = size.width - step / 2
        val mid = size.height / 2
        fun x(r: Float) = right - r * step
        fun y(l: Float): Float {
            val n = l.coerceAtMost((STRIP_LANES - 1).toFloat())
            val k = kotlin.math.ceil(n / 2f)
            return if (n.toInt() % 2 == 1) mid - k * lane else mid + k * lane
        }
        // The picked commit: a band across the strip behind it, and a ring round its dot.
        val selInk = if (selRow >= 0) Color(inks.node(tree, selRow)) else Color.Transparent
        if (selRow >= 0) {
            drawRect(selInk.copy(alpha = 0.16f), Offset(x(selRow.toFloat()) - step / 2, 0f), Size(step, size.height))
        }
        val stroke = Stroke(width = 1.6.dp.toPx(), cap = StrokeCap.Round)
        for (e in tree.edges) {
            val color = Color(inks.edge(tree, e))
            for (s in Tree.segments(e, tree.rows)) {
                val a = Offset(x(s.row1), y(s.lane1))
                val b = Offset(x(s.row2), y(s.lane2))
                if (s.curve && a.y != b.y) {
                    val xm = (a.x + b.x) / 2
                    drawPath(Path().apply { moveTo(a.x, a.y); cubicTo(xm, a.y, xm, b.y, b.x, b.y) }, color, style = stroke)
                } else {
                    drawLine(color, a, b, strokeWidth = stroke.width, cap = StrokeCap.Round)
                }
            }
        }
        val r = STRIP_DOT.toPx()
        for (row in 0 until tree.rows) {
            val n = tree.nodes[row]
            val at = Offset(x(row.toFloat()), y(n.lane.toFloat()))
            drawCircle(Color(inks.node(tree, row)), r, at)
            if (n.merge) drawCircle(c.bg, r * 0.45f, at)
            if (row == selRow) drawCircle(selInk, r * 1.9f, at, style = Stroke(1.6.dp.toPx()))
        }
    }
}

