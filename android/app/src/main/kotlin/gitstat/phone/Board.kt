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
import androidx.compose.foundation.gestures.scrollable
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.translate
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

/**
 * Each row's top in a vertical tree: [rowPx] a row, plus [extra] for the few rows [at] (sorted)
 * that are taller, so it's worked out from those few rather than from every row.
 */
internal class Tops(private val n: Int, private val rowPx: Int, private val at: IntArray, extra: IntArray) {
    /** Extra px of the taller rows up to and including each. */
    private val sum = IntArray(at.size).also { s -> var acc = 0; for (k in at.indices) { acc += extra[k]; s[k] = acc } }

    /** How many of the taller rows come before row [i]. */
    private fun before(i: Int): Int {
        var lo = 0
        var hi = at.size
        while (lo < hi) {
            val mid = (lo + hi) / 2
            if (at[mid] < i) lo = mid + 1 else hi = mid
        }
        return lo
    }

    /** Row [i]'s top; [n] gives the bottom of the last. */
    fun top(i: Int): Int {
        val k = before(i)
        return i * rowPx + (if (k > 0) sum[k - 1] else 0)
    }

    fun height(i: Int): Int = top(i + 1) - top(i)

    /** The row at [y] px from the top, or [n] past the last. */
    fun rowAt(y: Int): Int {
        var lo = 0
        var hi = n
        while (lo < hi) {
            val mid = (lo + hi) / 2
            if (top(mid + 1) <= y) lo = mid + 1 else hi = mid
        }
        return lo
    }
}

/**
 * Where a vertical tree is scrolled to, in px from its top. The tree lays out only what's on
 * screen, so it scrolls itself rather than through a scroll container measuring all of it.
 */
@Stable
internal class TreeScroll {
    private var exact = 0f
    var value by mutableIntStateOf(0)
        private set
    /** The furthest it scrolls; unknown until laid out. */
    var max by mutableIntStateOf(Int.MAX_VALUE)
        private set

    val state = androidx.compose.foundation.gestures.ScrollableState { d ->
        val to = (exact + d).coerceIn(0f, max.toFloat())
        val used = to - exact
        exact = to
        value = to.roundToInt()
        used
    }
    val isScrollInProgress: Boolean get() = state.isScrollInProgress

    fun limit(m: Int) {
        val v = m.coerceAtLeast(0)
        if (v != max) max = v
        if (exact > v) {
            exact = v.toFloat()
            value = v
        }
    }

    suspend fun scrollTo(to: Int) {
        state.scroll { scrollBy(to.coerceIn(0, max).toFloat() - exact) }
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
 * How many repos have branches not merged, as a number in a circle: red, green at 0 or grey
 * while some couldn't be read, with an amber ring when the last read failed. Tapping it opens the to-do list across all repos.
 */
@Composable
fun HealthBadge(snap: Snapshot, problem: String?, onClick: () -> Unit) {
    val c = LocalColors.current
    val red = snap.redCount
    val density = LocalDensity.current
    // Grows with the font size, so the number always fits.
    val d = 32.dp * maxOf(1f, density.fontScale)
    Box(
        Modifier.size(d)
            .background(c.of(snap.health), CircleShape)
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

/** A repo page's header: its icon, name and place, its branches by fate, and its clone on the phone. */
@Composable
private fun PageHeader(repo: Repo, login: String, position: String) {
    val c = LocalColors.current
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
    val health = remember(repo) { gitstat.core.RepoHealth.of(repo, System.currentTimeMillis() / 1000) }
    val fates = health.fates
    val tones = mapOf(gitstat.core.Fate.MERGED to c.purple, gitstat.core.Fate.IN_REVIEW to c.green, gitstat.core.Fate.HANGING to c.red)
    Text(
        androidx.compose.ui.text.buildAnnotatedString {
            val parts = gitstat.core.Fate.entries.mapNotNull { f -> fates[f]?.size?.takeIf { it > 0 }?.let { f to it } }
            when {
                repo.problem != null -> append("couldn't read")
                parts.isEmpty() -> append(health.unreadWords() ?: "only ${repo.defaultBranch}")
                else -> parts.forEachIndexed { i, (f, count) ->
                    if (i > 0) append("  ")
                    withStyle(androidx.compose.ui.text.SpanStyle(color = tones.getValue(f))) { append("● $count ${f.words}") }
                }
            }
            if (parts.isNotEmpty() && repo.problem == null) health.unreadWords()?.let { append("  $it") }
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
    val treeScroll = remember { TreeScroll() }
    val healthScroll = rememberScrollState()
    // Near the end of what was read, older history is read: the tree runs on as you scroll, as the PC's loads on scroll.
    val context = androidx.compose.ui.platform.LocalContext.current
    val ahead = with(androidx.compose.ui.platform.LocalDensity.current) { MORE_AHEAD.roundToPx() }
    LaunchedEffect(repo.slug) {
        androidx.compose.runtime.snapshotFlow { treeScroll.max - treeScroll.value < ahead }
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
            PageHeader(repo, login, position)
        }
        Box(Modifier.fillMaxWidth().height(1.dp).background(c.border))
        // The tree stays laid out under the health, so going back to it is instant.
        Box(Modifier.fillMaxWidth().weight(1f)) {
            if (repo.commits.isEmpty()) {
                Text(
                    "No commits read yet. Pull down to refresh.",
                    color = c.muted,
                    fontSize = 13.sp,
                    modifier = Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(14.dp),
                )
            } else {
                TreeCanvas(
                    repo, tree, rows, cells, current, treeScroll,
                    Modifier.fillMaxSize().scrollable(
                        treeScroll.state,
                        androidx.compose.foundation.gestures.Orientation.Vertical,
                        reverseDirection = true,
                    ),
                )
            }
            if (health) {
                // A tap anywhere but on a link goes back to the tree.
                Box(
                    Modifier.fillMaxSize().background(c.surface)
                        .pointerInput(Unit) { detectTapGestures { health = false } },
                ) {
                    Column(Modifier.fillMaxWidth().verticalScroll(healthScroll)) {
                        HealthView(repo, Modifier.fillMaxWidth())
                        Spacer(Modifier.height(24.dp))
                    }
                }
            }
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
        set(v) {
            field = v
            index = v.withIndex().associate { (i, id) -> id to i }
        }
    /** Each commit's row, by id. */
    var index: Map<String, Int> = emptyMap()
        private set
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
private fun TreeCanvas(
    repo: Repo,
    tree: Tree,
    rows: SnapshotStateMap<Int, Boolean>,
    table: Map<String, Cells>,
    current: Boolean,
    scroll: TreeScroll,
    modifier: Modifier = Modifier,
) {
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
    val ids = remember(repo.commits) { repo.commits.map { it.id } }

    // Only the pages laid out count, so this page goes live while it is, and forgets its cards when it isn't.
    DisposableEffect(mine) {
        mine.live = true
        onDispose {
            mine.live = false
            mine.opened.clear()
            mine.heights.clear()
        }
    }
    // Each row's top and, last, the bottom of the last, each row as tall as its tallest cell in
    // the repos laid out, as in one table. Worked out once per change (each frame while cards
    // glide), and read where rows are drawn, laid out and touched alike.
    val topsState = remember(mine, rowPx, ids) { derivedStateOf { tableTops(table.values, rowPx, ids.size) } }
    fun tops(): Tops = topsState.value
    fun rowH(i: Int): Int = tops().height(i)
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
    FollowRows(ids, rows, opened) { whole }

    // Only the rows on screen, and a screen's worth either side, are laid out and drawn: the
    // tree can hold a clone's whole history, far past what one layout could measure.
    var viewH by remember { mutableIntStateOf(0) }
    val windowState = remember(topsState) {
        derivedStateOf {
            val t = tops()
            val from = scroll.value - viewH
            val to = scroll.value + 2 * viewH
            fun rowAt(y: Int): Int = t.rowAt(y)
            rowAt(from).coerceIn(0, ids.size) to (rowAt(to) + 1).coerceIn(0, ids.size)
        }
    }
    val window by windowState
    val bottomPad = with(density) { 30.dp.roundToPx() }

    Box(
        modifier
            .layout { m, cons ->
                val h = cons.maxHeight
                if (viewH != h) viewH = h
                scroll.limit(tops().top(ids.size) + bottomPad - h)
                val p = m.measure(cons.copy(minHeight = h, maxHeight = h))
                layout(p.width, h) { p.place(0, 0) }
            }
            .clipToBounds()
            .commitTouches(
                repo,
                rowAt = { at, _ ->
                    val t = tops()
                    val y = at.y + scroll.value
                    t.rowAt(y.toInt()).takeIf { it < tree.rows && y >= 0 }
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
        Canvas(Modifier.matchParentSize().clipToBounds()) {
            val (first, last) = window
            translate(top = -scroll.value.toFloat()) {
                val pen = TreePen(this, tops(), tree, inks, lanes, rowPx, first, last)
                pen.borders(c.border)
                pen.grounds(opened, ids, capPx, dark)
                if (selRow >= 0) pen.selection(selRow, maxOf(rowPx, heights[ids[selRow]] ?: rowPx))
                pen.edges()
                pen.dots(opened, ids, selRow, c.surface)
            }
        }
        // Each commit's subject beside its dot, and an open row's card under it, at its row's top.
        val (first, last) = window
        TreeRows(
            repo, tree, inks, mine, first until last, row, lineGap, capPx, cut, scroll, ::tops,
            Modifier.fillMaxSize().padding(start = treeW),
        )
    }
}

/**
 * Each row's top and, last, the bottom of the last, each row as tall as its tallest cell in
 * the [cells] laid out, as in one table.
 */
private fun tableTops(cells: Collection<Cells>, rowPx: Int, n: Int): Tops {
    // Most rows are one line tall: only the few that aren't (open, or measured taller) are summed.
    val live = cells.filter { it.live }
    val special = java.util.TreeSet<Int>()
    for (cell in live) {
        for (id in cell.opened.keys) cell.index[id]?.let { special += it }
        for ((id, h) in cell.heights) if (h > rowPx) cell.index[id]?.let { special += it }
    }
    val at = special.filter { it < n }.toIntArray()
    val extra = IntArray(at.size) { k -> maxOf(rowPx, live.maxOfOrNull { it.extent(at[k], rowPx) } ?: rowPx) - rowPx }
    return Tops(n, rowPx, at, extra)
}

/**
 * Opens a repo's cards where the shared [rows] are open and shuts them where none is, the one
 * [whole] names whole. Watched as state, so a tap opens the row at once, in every repo, not at
 * the next recomposition.
 */
@Composable
private fun FollowRows(ids: List<String>, rows: SnapshotStateMap<Int, Boolean>, opened: MutableMap<String, OpenRow>, whole: () -> String?) {
    LaunchedEffect(ids) {
        var first = true
        androidx.compose.runtime.snapshotFlow { ids.indices.map { rows[it] == true } to whole() }.collect { (want, w) ->
            for (i in ids.indices) {
                val o = opened[ids[i]]
                if (want[i] && o == null) opened[ids[i]] = OpenRow().also { it.whole = ids[i] == w; it.instant = first }
                else if (o != null && o.open != want[i]) o.open = want[i]
                if (o != null && want[i]) o.whole = ids[i] == w
            }
            first = false
        }
    }
}

/** Draws a repo's tree page on [d], rows [first] to [last]: borders, open and selected grounds, edges and dots. */
private class TreePen(
    private val d: DrawScope,
    private val t: Tops,
    private val tree: Tree,
    private val inks: TreeInks,
    private val lanes: Int,
    private val rowPx: Int,
    private val first: Int,
    private val last: Int,
) {
    private val lanePx = with(d) { LANE.toPx() }
    private val x0 = with(d) { 7.dp.toPx() } + lanePx / 2

    private fun x(l: Float) = x0 + l.coerceAtMost((lanes - 1).toFloat()) * lanePx

    // A dot sits on its row's first line, however tall the row has grown.
    private fun y(r: Float): Float {
        val i = r.toInt().coerceIn(0, tree.rows)
        return t.top(i) + rowPx / 2f
    }

    /** The cells' borders, as on the PC: a crisp line between rows, all the way across. */
    fun borders(color: Color) = with(d) {
        val line = 1.dp.toPx().coerceAtLeast(1f)
        for (i in maxOf(1, first) until minOf(tree.rows, last + 1)) {
            val y = kotlin.math.floor(t.top(i).toFloat()) + line / 2
            drawLine(color, Offset(0f, y), Offset(size.width, y), line)
        }
    }

    /** Open rows on a darker ground tinted in their dot's colour, all the way across. */
    fun grounds(opened: Map<String, OpenRow>, ids: List<String>, capPx: Int, dark: Boolean) = with(d) {
        for (r in first until minOf(tree.rows, last)) {
            val o = opened[ids[r]] ?: continue
            val k = if (o.natural > 0) (o.height.value / minOf(o.natural, capPx)).coerceIn(0f, 1f) else 0f
            if (k > 0f) {
                val at = Offset(0f, t.top(r).toFloat())
                val sz = Size(size.width, (t.top(r + 1) - t.top(r)).toFloat())
                drawRect(Color.Black.copy(alpha = (if (dark) 0.40f else 0.12f) * k), at, sz)
                drawRect(Color(inks.node(tree, r)).copy(alpha = 0.08f * k), at, sz)
            }
        }
    }

    /** The selected row, [h] tall, tinted in its dot's colour. */
    fun selection(row: Int, h: Int) = with(d) {
        drawRect(Color(inks.node(tree, row)).copy(alpha = 0.16f), Offset(0f, t.top(row).toFloat()), Size(size.width, h.toFloat()))
    }

    fun edges() = with(d) {
        val stroke = Stroke(width = 1.6.dp.toPx(), cap = StrokeCap.Round)
        for (e in tree.edges) {
            val color = Color(inks.edge(tree, e))
            for (s in Tree.segments(e, tree.rows)) {
                if (maxOf(s.row1, s.row2) < first - 1 || minOf(s.row1, s.row2) > last + 1) continue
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
    }

    /** The dots, ringed where the row is selected or open; a merge's has a [hole]. */
    fun dots(opened: Map<String, OpenRow>, ids: List<String>, selRow: Int, hole: Color) = with(d) {
        val r = DOT.toPx()
        for (row in first until minOf(tree.rows, last)) {
            val n = tree.nodes[row]
            val at = Offset(x(n.lane.toFloat()), y(row.toFloat()))
            val ink = Color(inks.node(tree, row))
            drawCircle(ink, r, at)
            if (n.merge) drawCircle(hole, r * 0.45f, at)
            val o = opened[ids[row]]
            if (row == selRow || o?.open == true) drawCircle(ink, r * 1.9f, at, style = Stroke(1.6.dp.toPx()))
        }
    }
}

/**
 * The commits of [shown] beside their dots, each with its open card under it, placed at its
 * row's top in [tops] less [scroll]: read while placing, so a scroll moves the rows without
 * measuring them again.
 */
@Composable
private fun TreeRows(
    repo: Repo,
    tree: Tree,
    inks: TreeInks,
    mine: Cells,
    shown: IntRange,
    row: Dp,
    lineGap: Dp,
    capPx: Int,
    cut: MutableMap<String, Int>,
    scroll: TreeScroll,
    tops: () -> Tops,
    modifier: Modifier,
) {
    androidx.compose.ui.layout.Layout(
        content = {
            for (i in shown) {
                val commit = repo.commits[i]
                androidx.compose.runtime.key(commit.id) {
                    TreeRow(repo, tree, inks, i, mine, row, lineGap, capPx, cut)
                }
            }
        },
        modifier = modifier,
    ) { ms, cons ->
        val t = tops()
        val ps = ms.map { it.measure(cons.copy(minHeight = 0, maxHeight = androidx.compose.ui.unit.Constraints.Infinity)) }
        layout(cons.maxWidth, cons.maxHeight) {
            val top = scroll.value
            ps.forEachIndexed { k, p -> p.place(0, t.top(shown.first + k) - top) }
        }
    }
}

/** One commit beside its dot: its message's first line, the row as tall as it needs, and its card under it while open. */
@Composable
private fun TreeRow(repo: Repo, tree: Tree, inks: TreeInks, i: Int, mine: Cells, row: Dp, lineGap: Dp, capPx: Int, cut: MutableMap<String, Int>) {
    val c = LocalColors.current
    val commit = repo.commits[i]
    val heights = mine.heights
    val o = mine.opened[commit.id]
    val all = if (commit.body.isEmpty()) commit.subject else commit.subject + "\n" + commit.body
    Column(Modifier.fillMaxWidth()) {
        // The message, the row as tall as it needs: its first line level with the dot.
        Row(
            Modifier.heightIn(min = row).padding(end = 8.dp)
                .onSizeChanged { if (heights[commit.id] != it.height) heights[commit.id] = it.height },
            verticalAlignment = androidx.compose.ui.Alignment.Top,
        ) {
            // The message's first line; open, the rest of it runs on in the card under it.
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
            val rest = all.substring((cut[commit.id] ?: all.length).coerceIn(0, all.length)).trim()
            OpenCard(repo, tree, i, inks, o, capPx, rest) { mine.opened.remove(commit.id) }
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
                BodyLook.DETAILS,
                modifier = Modifier.align(androidx.compose.ui.Alignment.BottomStart).onSizeChanged { o.details = it.height },
            )
        }
    }
}
