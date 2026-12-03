package gitstat.phone

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.ui.draw.clip
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.wrapContentHeight
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.snapshots.SnapshotStateMap
import androidx.compose.runtime.remember
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.FastOutSlowInEasing
import androidx.compose.animation.core.tween
import androidx.compose.runtime.Stable
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.layout.layout
import kotlin.math.roundToInt
import gitstat.core.Repo
import gitstat.core.Snapshot
import gitstat.core.Tree
import gitstat.core.tree

/**
 * Each repo's tree, laid out again only for a repo that changed: reading older history for one
 * repo then lays out that one alone.
 */
@Composable
internal fun rememberTrees(repos: List<Repo>): Map<String, Tree> {
    val cache = remember { HashMap<String, Pair<Repo, Tree>>() }
    return remember(repos) {
        val trees = repos.associate { r ->
            val had = cache[r.slug]
            r.slug to (if (had != null && had.first === r) had.second else r.tree().also { cache[r.slug] = r to it })
        }
        cache.keys.retainAll(trees.keys)
        trees
    }
}

/** [slug]'s clone on the phone, and whether it's being cloned; recomposes only when those change. */
@Composable
internal fun rememberLocal(slug: String): Pair<gitstat.core.LocalStatus?, Boolean> {
    val ui = Hub.state.collectAsState()
    val local by remember(slug) {
        androidx.compose.runtime.derivedStateOf {
            ui.value.local.firstOrNull { it.slug.equals(slug, ignoreCase = true) } to (ui.value.cloning == slug)
        }
    }
    return local
}

/** Rows and lanes of the columns' trees. */
private val ROW = 32.dp
private val LANE = 16.dp
private val DOT = 5.dp


/**
 * One repo per screen, its tree filling the width: swipe sideways for the next repo (red ones
 * first), scroll down through the repo's history. Each page has the repo's dot, name and
 * state on top; tapping it opens the repo's branches and pull requests.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
fun Board(
    snap: Snapshot,
    /** The repo to open at, such as one tapped in the horizontal view. */
    focus: String?,
    problem: String?,
    menu: @Composable () -> Unit,
    onHealth: () -> Unit,
    /** A repo's tab was tapped: back to the list of rows, that repo lit. */
    onTab: (Repo) -> Unit,
    /** A repo's header was held: its menu. */
    onMenu: (Repo) -> Unit = {},
    /** The repo on screen changed: a pull down reads only that one. */
    onCurrent: (String) -> Unit = {},
) {
    val repos = remember(snap) { snap.sorted() }
    val trees = rememberTrees(repos)
    val start = remember(snap, focus) { repos.indexOfFirst { it.slug == focus }.coerceAtLeast(0) }
    val pager = rememberPagerState(initialPage = start) { repos.size }
    LaunchedEffect(focus) { if (focus != null) pager.scrollToPage(start) }
    val pills = rememberLazyListState()
    // The rows open across every repo, by their place from the newest, as the PC's table opens a row.
    val openRows = remember { mutableStateMapOf<Int, Boolean>() }
    // Every repo's tree scrolls together, as the PC's columns do: the page on screen leads, the rest follow.
    val sharedScroll = remember { mutableIntStateOf(0) }
    // Every repo's cells, so a row is as tall in each as in the tallest laid out: the pages are columns of one table.
    val table = remember { mutableMapOf<String, Cells>() }
    val cells = remember(repos) {
        repos.associate { r -> r.slug to table.getOrPut(r.slug) { Cells() }.also { it.ids = r.commits.map { c -> c.id } } }
            .also { live -> table.keys.retainAll(live.keys) }
    }
    // The pill of the repo on screen stays in view as you swipe.
    LaunchedEffect(pager.currentPage, repos) { repos.getOrNull(pager.currentPage)?.let { onCurrent(it.slug) } }
    LaunchedEffect(pager.currentPage) {
        if (repos.isNotEmpty()) pills.animateScrollToItem((pager.currentPage - 1).coerceAtLeast(0))
    }
    Column(Modifier.fillMaxSize()) {
        // The view switch and the menu on a row of their own, top right; the pills below get the whole width.
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) { menu() }
        Row(verticalAlignment = androidx.compose.ui.Alignment.CenterVertically) {
            LazyRow(
                state = pills,
                modifier = Modifier.fillMaxWidth(),
                contentPadding = PaddingValues(horizontal = 8.dp, vertical = 8.dp),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                item(key = "health") { HealthBadge(snap, problem, onHealth) }
                itemsIndexed(repos, key = { _, r -> r.slug }) { i, repo ->
                    Pill(repo, selected = i == pager.currentPage) { onTab(repo) }
                }
            }
        }
        // The pages either side kept laid out, so a swipe finds them ready.
        HorizontalPager(state = pager, modifier = Modifier.fillMaxSize(), beyondViewportPageCount = 1, key = { repos[it].slug }) { page ->
            val repo = repos[page]
            RepoPage(repo, trees.getValue(repo.slug), snap.login, "${page + 1} / ${repos.size}", openRows, sharedScroll, cells, current = page == pager.currentPage, onMenu = onMenu)
        }
    }
}

/**
 * How many repos have branches not merged, as a number in a circle: red, or green at 0, with
 * an amber ring when the last read failed. Tapping it opens the to-do list across all repos.
 */
@Composable
fun HealthBadge(snap: Snapshot, problem: String?, onClick: () -> Unit) {
    val c = LocalColors.current
    val red = snap.redCount
    val fill = if (red > 0) c.red else c.green
    val density = LocalDensity.current
    // Grows with the font size, so the number always fits.
    val d = 32.dp * maxOf(1f, density.fontScale)
    Box(
        Modifier.size(d)
            .background(fill, CircleShape)
            .then(if (problem != null) Modifier.border(2.dp, c.amber, CircleShape) else Modifier)
            .clip(CircleShape)
            .clickable(onClick = onClick),
        contentAlignment = androidx.compose.ui.Alignment.Center,
    ) {
        Text("$red", color = Color.White, fontWeight = FontWeight.Bold, fontSize = 14.sp, maxLines = 1)
    }
}

/** A repo's tab: its icon and name in a pill; the repo on screen has its pill filled. */
@Composable
private fun Pill(repo: Repo, selected: Boolean, onClick: () -> Unit) {
    val c = LocalColors.current
    val shape = RoundedCornerShape(50)
    Row(
        Modifier
            .background(if (selected) c.text.copy(alpha = 0.12f) else c.surface, shape)
            .border(1.dp, if (selected) c.of(repo.health) else c.border, shape)
            .clip(shape)
            .clickable(onClick = onClick)
            .padding(start = 8.dp, end = 12.dp, top = 6.dp, bottom = 6.dp),
        verticalAlignment = androidx.compose.ui.Alignment.CenterVertically,
    ) {
        RepoMark(repo, 18.dp)
        Spacer(Modifier.width(6.dp))
        Text(
            repo.name,
            color = c.text,
            fontSize = 14.sp,
            fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
            maxLines = 1,
        )
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun RepoPage(
    repo: Repo,
    tree: Tree,
    login: String,
    position: String,
    rows: SnapshotStateMap<Int, Boolean>,
    sharedScroll: androidx.compose.runtime.MutableIntState,
    cells: Map<String, Cells>,
    current: Boolean,
    onMenu: (Repo) -> Unit,
) {
    val c = LocalColors.current
    // The header opens the repo's health in place of its tree, as on the PC; again, or back, shuts it.
    var health by remember(repo.slug) { mutableStateOf(false) }
    androidx.activity.compose.BackHandler(enabled = health) { health = false }
    // The header stays put over the page; under it the tree, or the health, scrolls on its own.
    val treeScroll = rememberScrollState()
    val healthScroll = rememberScrollState()
    // Near the end of what was read, older history is read: the tree runs on as you scroll, as the PC's loads on scroll.
    val context = androidx.compose.ui.platform.LocalContext.current
    val ahead = with(androidx.compose.ui.platform.LocalDensity.current) { MORE_AHEAD.roundToPx() }
    LaunchedEffect(repo.slug) {
        androidx.compose.runtime.snapshotFlow { treeScroll.maxValue - treeScroll.value < ahead }
            .collect { near -> if (near && !health) Hub.more(context, repo.slug) }
    }
    // The page on screen tells where the trees stand; the pages beside it, half seen while swiping, stand there too.
    LaunchedEffect(current) {
        if (current) {
            // A shorter repo stops at its own end, but the shared place stays: only the finger
            // moving this page moves it, so swiping past a short repo keeps the others where they were.
            treeScroll.scrollTo(sharedScroll.intValue)
            androidx.compose.runtime.snapshotFlow { treeScroll.value }.collect {
                if (treeScroll.isScrollInProgress) sharedScroll.intValue = it
            }
        } else {
            androidx.compose.runtime.snapshotFlow { sharedScroll.intValue }.collect { treeScroll.scrollTo(it) }
        }
    }
    Column(
        Modifier.fillMaxSize().padding(horizontal = 8.dp)
            .background(c.surface, RoundedCornerShape(12.dp))
            .border(1.dp, c.border, RoundedCornerShape(12.dp))
            .clip(RoundedCornerShape(12.dp)),
    ) {
        Column(
            Modifier.fillMaxWidth()
                .combinedClickable(onLongClick = { onMenu(repo) }) { health = !health }
                .padding(horizontal = 14.dp, vertical = 8.dp),
        ) {
            Row(verticalAlignment = androidx.compose.ui.Alignment.CenterVertically) {
                RepoMark(repo, 24.dp)
                Spacer(Modifier.width(10.dp))
                Text(
                    repo.name,
                    color = c.text,
                    fontWeight = FontWeight.SemiBold,
                    fontSize = 17.sp,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                Text(position, color = c.muted, fontSize = 12.sp)
            }
            // The repo summed up, as the PC's column header: its branches by fate, each count in its colour.
            val fates = remember(repo) { gitstat.core.RepoHealth.of(repo, System.currentTimeMillis() / 1000).fates }
            val tones = mapOf(gitstat.core.Fate.MERGED to c.purple, gitstat.core.Fate.IN_REVIEW to c.green, gitstat.core.Fate.HANGING to c.red)
            Text(
                androidx.compose.ui.text.buildAnnotatedString {
                    val parts = gitstat.core.Fate.entries.mapNotNull { f -> fates[f]?.size?.takeIf { it > 0 }?.let { f to it } }
                    when {
                        repo.problem != null -> append("couldn't read")
                        parts.isEmpty() -> append("only ${repo.defaultBranch}")
                        else -> parts.forEachIndexed { i, (f, count) ->
                            if (i > 0) append("  ")
                            withStyle(androidx.compose.ui.text.SpanStyle(color = tones.getValue(f))) { append("● $count ${f.words}") }
                        }
                    }
                    if (repo.owner != login) append(" · ${repo.owner}")
                },
                color = c.muted,
                fontSize = 13.sp,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            // Its clone on the phone, if any: the PC's status text, in its colour.
            val (local, cloning) = rememberLocal(repo.slug)
            if (cloning) {
                Text("Cloning…", color = c.muted, fontSize = 13.sp, maxLines = 1)
            } else if (local != null) {
                Text(local.line(), color = toneColor(local.tone), fontSize = 13.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        Box(Modifier.fillMaxWidth().height(1.dp).background(c.border))
        Column(Modifier.fillMaxWidth().weight(1f).verticalScroll(if (health) healthScroll else treeScroll)) {
            if (health) {
                HealthView(repo, Modifier.fillMaxWidth())
            } else if (repo.commits.isEmpty()) {
                Text("No commits read yet. Pull down to refresh.", color = c.muted, fontSize = 13.sp, modifier = Modifier.padding(14.dp))
            } else {
                TreeCanvas(repo, tree, rows, cells, current)
            }
            Spacer(Modifier.height(24.dp))
        }
    }
}

/** How far from the end of a tree's history its older history starts being read. */
internal val MORE_AHEAD = 1200.dp

/** How tall an open row's card is at most, as on the PC; past it, it scrolls inside. */
private val CAP = 216.dp
/** How long a row takes to open or close. */
private const val OPEN_MS = 260

/**
 * A row of the vertical tree opened to show its commit's card under its subject: its card's
 * height glides between 0 and what the card needs (up to [CAP] unless shown [whole]), and the
 * card fades in with it.
 */
/** A repo's column of the vertical table: its commits, their open cards and how tall each row's text is. */
@Stable
internal class Cells {
    var ids: List<String> = emptyList()
    /** Laid out now (on screen or beside it): only these columns set a row's height. */
    var live by mutableStateOf(false)
    internal val opened = mutableStateMapOf<String, OpenRow>()
    /** Each row's text height, its whole message's when open. */
    val heights = mutableStateMapOf<String, Int>()

    /** Px row [i] takes in this column: its text, at least a line, and its card. */
    fun extent(i: Int, rowPx: Int): Int {
        val id = ids.getOrNull(i) ?: return 0
        return maxOf(rowPx, heights[id] ?: rowPx) + (opened[id]?.height?.value?.roundToInt() ?: 0)
    }
}

@Stable
internal class OpenRow {
    val height = Animatable(0f)
    var open by mutableStateOf(true)
    /** Made for a row already open as its page was laid out: it starts open, without gliding. */
    var instant = false
    var whole by mutableStateOf(false)
    /** Px the card takes laid out whole, once it has been. */
    var natural by mutableIntStateOf(0)
    /** Px the card's details (who, when, size, branches) take. */
    var details by mutableIntStateOf(0)
    /** Px the rest of the message takes as shown. */
    var restH by mutableIntStateOf(0)
}

/**
 * The repo's tree, a row per commit with its subject beside its dot. A tap on a row opens it
 * to its commit's whole card, as big mode's rows do on the PC (long cards are capped and scroll
 * inside; a long hold opens one whole); a tap on an open row closes it. The tree's lines stretch with the rows.
 */
@Composable
private fun TreeCanvas(repo: Repo, tree: Tree, rows: SnapshotStateMap<Int, Boolean>, table: Map<String, Cells>, current: Boolean) {
    val c = LocalColors.current
    val dark = isSystemInDarkTheme()
    val inks = remember(dark) { TreeInks(dark) }
    val density = LocalDensity.current
    // Rows grow with the phone's font size, so subjects are never cut.
    val row = ROW * maxOf(1f, density.fontScale)
    val rowPx = with(density) { row.roundToPx() }
    val capPx = with(density) { (CAP * maxOf(1f, density.fontScale)).roundToPx() }
    val lanes = tree.width.coerceAtMost(MAX_LANES)
    val treeW: Dp = LANE * lanes + 14.dp
    val mine = table.getValue(repo.slug)
    // Where each row's first line ends: an open row's card goes on from there.
    val cut = remember(repo.slug) { mutableStateMapOf<String, Int>() }
    val opened = mine.opened
    // The commit a hold opened whole, past the cap; the page left, it goes back to the cap.
    var whole by remember(repo.slug) { mutableStateOf<String?>(null) }
    LaunchedEffect(current) {
        if (!current) {
            whole = null
            opened.values.forEach { it.whole = false }
        }
    }
    // Each row's height, its whole message's: at least a line's.
    val heights = mine.heights
    // Room above and below a message, so a one-line row is exactly [row] tall.
    val lineGap = with(density) { ((row.toPx() - 18.sp.toPx()) / 2).coerceAtLeast(0f).toDp() }
    val sel = LocalTouch.current.selected?.takeIf { it.first == repo.slug }?.second
    val selRow = repo.commits.indexOfFirst { it.id == sel }
    val ids = repo.commits.map { it.id }

    // Only the pages laid out count, so this page goes live while it is, and forgets its cards when it isn't.
    DisposableEffect(mine) {
        mine.live = true
        onDispose {
            mine.live = false
            mine.opened.clear()
            mine.heights.clear()
        }
    }
    /**
     * Each row's top and, last, the bottom of the last, each row as tall as its tallest cell in
     * the repos laid out, as in one table. Worked out once per change (each frame while cards
     * glide), and read where rows are drawn, laid out and touched alike.
     */
    val topsState = remember(mine, rowPx, ids) {
        derivedStateOf {
            val live = table.values.filter { it.live }
            val out = IntArray(ids.size + 1)
            for (i in ids.indices) out[i + 1] = out[i] + maxOf(rowPx, live.maxOfOrNull { it.extent(i, rowPx) } ?: rowPx)
            out
        }
    }
    fun tops(): IntArray = topsState.value
    fun rowH(i: Int): Int = tops().let { it[i + 1] - it[i] }
    // Rows open across every repo, as on the PC's table: a tap opens or shuts the row, by its place.
    fun toggle(id: String, open: Boolean? = null) {
        val i = ids.indexOf(id)
        if (i < 0) return
        if (open ?: (rows[i] != true)) {
            rows[i] = true
        } else {
            rows.remove(i)
            if (whole == id) whole = null
        }
    }
    // Each repo's cells follow the shared rows: opening where one is open, shutting where none is.
    // Watched as state, so a tap opens the row at once, in every repo, not at the next recomposition.
    LaunchedEffect(ids) {
        var first = true
        androidx.compose.runtime.snapshotFlow { ids.indices.map { rows[it] == true } to whole }.collect { (want, w) ->
            for (i in ids.indices) {
                val o = opened[ids[i]]
                if (want[i] && o == null) opened[ids[i]] = OpenRow().also { it.whole = ids[i] == w; it.instant = first }
                else if (o != null && o.open != want[i]) o.open = want[i]
                if (o != null && want[i]) o.whole = ids[i] == w
            }
            first = false
        }
    }

    Box(
        Modifier.fillMaxWidth()
            .layout { m, cons ->
                val h = tops().last() + 6.dp.roundToPx()
                val p = m.measure(cons.copy(minHeight = h, maxHeight = h))
                layout(p.width, h) { p.place(0, 0) }
            }
            .commitTouches(
                repo,
                rowAt = { at, _ ->
                    val t = tops()
                    (0 until tree.rows).firstOrNull { at.y >= t[it] && at.y < t[it + 1] }
                },
                pick = { pick(repo, tree, it, inks) },
                onCommit = { toggle(it.commit.id) },
                // A hold opens the row with this commit's card whole, past the cap, until the page is left;
                // held again, it goes back to the cap.
                sweeps = false,
                onHold = { p ->
                    val id = p.commit.id
                    if (whole == id && opened[id]?.open == true) {
                        whole = null
                        opened[id]?.whole = false
                    } else {
                        toggle(id, open = true)
                        whole = id
                    }
                },
            ),
    ) {
        Canvas(Modifier.matchParentSize()) {
            val t = tops()
            val lanePx = LANE.toPx()
            val x0 = 7.dp.toPx() + lanePx / 2
            fun x(l: Float) = x0 + l.coerceAtMost((lanes - 1).toFloat()) * lanePx
            // A dot sits on its row's first line, however tall the row has grown.
            fun y(r: Float): Float {
                val i = r.toInt().coerceIn(0, tree.rows)
                return t[i] + rowPx / 2f
            }
            // The cells' borders, as on the PC: a crisp line between rows, all the way across.
            val line = 1.dp.toPx().coerceAtLeast(1f)
            for (i in 1 until tree.rows) {
                val y = kotlin.math.floor(t[i].toFloat()) + line / 2
                drawLine(c.border, Offset(0f, y), Offset(size.width, y), line)
            }
            // Open rows tinted in their dot's colour, all the way across.
            for (r in 0 until tree.rows) {
                val o = opened[ids[r]] ?: continue
                val k = if (o.natural > 0) (o.height.value / minOf(o.natural, capPx)).coerceIn(0f, 1f) else 0f
                if (k > 0f) {
                    // A darker ground, tinted in its dot's colour.
                    val at = Offset(0f, t[r].toFloat())
                    val sz = Size(size.width, (t[r + 1] - t[r]).toFloat())
                    drawRect(Color.Black.copy(alpha = (if (dark) 0.40f else 0.12f) * k), at, sz)
                    drawRect(Color(inks.node(tree, r)).copy(alpha = 0.08f * k), at, sz)
                }
            }
            val selColor = if (selRow >= 0) Color(inks.node(tree, selRow)) else Color.Transparent
            if (selRow >= 0) drawRect(selColor.copy(alpha = 0.16f), Offset(0f, t[selRow].toFloat()), Size(size.width, maxOf(rowPx, heights[ids[selRow]] ?: rowPx).toFloat()))
            val stroke = Stroke(width = 1.6.dp.toPx(), cap = StrokeCap.Round)
            for (e in tree.edges) {
                val color = Color(inks.edge(tree, e))
                for (s in Tree.segments(e, tree.rows)) {
                    val a = Offset(x(s.lane1), y(s.row1))
                    val b = Offset(x(s.lane2), y(s.row2))
                    if (s.curve && a.x != b.x) {
                        // The bend keeps its shape at the top of a grown row, then runs straight down.
                        val bend = minOf(b.y - a.y, rowPx.toFloat())
                        val ym = a.y + bend / 2
                        val p = Path().apply {
                            moveTo(a.x, a.y)
                            cubicTo(a.x, ym, b.x, ym, b.x, a.y + bend)
                            if (a.y + bend < b.y) lineTo(b.x, b.y)
                        }
                        drawPath(p, color, style = stroke)
                    } else {
                        drawLine(color, a, b, strokeWidth = stroke.width, cap = StrokeCap.Round)
                    }
                }
            }
            val r = DOT.toPx()
            for (row in 0 until tree.rows) {
                val n = tree.nodes[row]
                val at = Offset(x(n.lane.toFloat()), y(row.toFloat()))
                val ink = Color(inks.node(tree, row))
                drawCircle(ink, r, at)
                if (n.merge) drawCircle(c.surface, r * 0.45f, at)
                val o = opened[ids[row]]
                if (row == selRow || o?.open == true) drawCircle(ink, r * 1.9f, at, style = Stroke(1.6.dp.toPx()))
            }
        }
        // Each commit's subject beside its dot, and an open row's card under it.
        Column(Modifier.padding(start = treeW)) {
            for ((i, commit) in repo.commits.withIndex()) {
                val o = opened[commit.id]
                // As tall as the row's tallest cell in any repo, so every repo's rows line up.
                Column(
                    Modifier.fillMaxWidth().layout { m, cons ->
                        val p = m.measure(cons.copy(minHeight = 0, maxHeight = androidx.compose.ui.unit.Constraints.Infinity))
                        val h = maxOf(p.height, rowH(i))
                        layout(p.width, h) { p.place(0, 0) }
                    },
                ) {
                    // The message, the row as tall as it needs: its first line level with the dot.
                    Row(
                        Modifier.heightIn(min = row).padding(end = 8.dp)
                            .onSizeChanged { if (heights[commit.id] != it.height) heights[commit.id] = it.height },
                        verticalAlignment = androidx.compose.ui.Alignment.Top,
                    ) {
                        // The message's first line; open, the rest of it runs on in the card under it.
                        val all = if (commit.body.isEmpty()) commit.subject else commit.subject + "\n" + commit.body
                        val isOpen = o?.open == true
                        Text(
                            all,
                            color = c.text,
                            fontSize = 13.sp,
                            lineHeight = 18.sp,
                            maxLines = 1,
                            overflow = if (isOpen) TextOverflow.Clip else TextOverflow.Ellipsis,
                            onTextLayout = { t -> t.getLineEnd(0, visibleEnd = true).let { if (cut[commit.id] != it) cut[commit.id] = it } },
                            modifier = Modifier.weight(1f).padding(vertical = lineGap),
                        )
                    }
                    if (o != null) {
                        val all = if (commit.body.isEmpty()) commit.subject else commit.subject + "\n" + commit.body
                        val rest = all.substring((cut[commit.id] ?: all.length).coerceIn(0, all.length)).trim()
                        OpenCard(repo, tree, i, inks, o, capPx, rest) { opened.remove(commit.id) }
                    }
                }
            }
        }
    }
}

/** The card of an open row, its height gliding to fit it; [onClosed] once it has shut. */
@Composable
private fun OpenCard(repo: Repo, tree: Tree, row: Int, inks: TreeInks, o: OpenRow, capPx: Int, rest: String, onClosed: () -> Unit) {
    val c = LocalColors.current
    val density = LocalDensity.current
    val gapPx = with(density) { 5.dp.roundToPx() }
    val padPx = with(density) { 10.dp.roundToPx() }
    // Every open card is the same fixed height, as on the PC, so its details and links sit in the
    // same place on every row; held open whole, it grows to all of its message.
    val full = (if (rest.isEmpty()) 0 else o.restH + gapPx) + o.details + padPx
    val natural = if (o.whole) maxOf(capPx, full) else capPx
    SideEffect { o.natural = natural }
    val target = if (o.open) natural else 0
    LaunchedEffect(target, o.open) {
        if (o.instant) {
            o.instant = false
            o.height.snapTo(target.toFloat())
        } else {
            o.height.animateTo(target.toFloat(), tween(OPEN_MS, easing = FastOutSlowInEasing))
        }
        if (!o.open) onClosed()
    }
    // Nothing scrolls: at the fixed height the message gets the lines left above the details,
    // cut with "…"; held open whole, all of it.
    val lines = if (o.whole) Int.MAX_VALUE else with(density) {
        ((capPx - o.details - gapPx - padPx) / 18.sp.toPx()).toInt().coerceAtLeast(1)
    }
    Box(
        Modifier.fillMaxWidth()
            .layout { m, cons ->
                val h = o.height.value.roundToInt()
                val p = m.measure(cons.copy(minHeight = h, maxHeight = h))
                layout(p.width, h) { p.place(0, 0) }
            }
            .clipToBounds()
            .graphicsLayer {
                // The card fades with its height.
                alpha = (o.height.value / capPx.coerceAtLeast(1)).coerceIn(0f, 1f)
            },
    ) {
        // The rest of the message at the top, on from the row's line; who, when and the links at the bottom.
        Box(
            Modifier.fillMaxWidth().wrapContentHeight(androidx.compose.ui.Alignment.Top, unbounded = true)
                .height(with(density) { natural.toDp() })
                .padding(start = 2.dp, end = 12.dp, bottom = 10.dp),
        ) {
            if (rest.isNotEmpty()) {
                Text(
                    rest,
                    color = c.text,
                    fontSize = 13.sp,
                    lineHeight = 18.sp,
                    maxLines = lines,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.onSizeChanged { o.restH = it.height },
                )
            }
            CommitBody(
                pick(repo, tree, row, inks),
                subject = false,
                message = false,
                modifier = Modifier.align(androidx.compose.ui.Alignment.BottomStart).onSizeChanged { o.details = it.height },
            )
        }
    }
}
