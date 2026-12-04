package gitstat.phone

import android.content.Context
import android.content.res.Configuration
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.glance.GlanceId
import androidx.glance.GlanceModifier
import androidx.glance.Image
import androidx.glance.ImageProvider
import androidx.glance.LocalContext
import androidx.glance.LocalSize
import androidx.glance.action.actionStartActivity
import androidx.glance.appwidget.action.actionStartActivity
import androidx.glance.action.clickable
import androidx.glance.appwidget.GlanceAppWidget
import androidx.glance.appwidget.GlanceAppWidgetReceiver
import androidx.glance.appwidget.SizeMode
import androidx.glance.appwidget.cornerRadius
import androidx.glance.appwidget.provideContent
import androidx.glance.background
import androidx.glance.color.ColorProvider
import androidx.glance.layout.Alignment
import androidx.glance.layout.Box
import androidx.glance.layout.Column
import androidx.glance.layout.ContentScale
import androidx.glance.layout.Row
import androidx.glance.layout.Spacer
import androidx.glance.layout.fillMaxSize
import androidx.glance.layout.fillMaxWidth
import androidx.glance.layout.height
import androidx.glance.layout.padding
import androidx.glance.layout.size
import androidx.glance.layout.width
import androidx.glance.text.FontWeight
import androidx.glance.text.Text
import androidx.glance.text.TextAlign
import androidx.glance.text.TextStyle
import androidx.glance.appwidget.lazy.LazyColumn
import androidx.glance.appwidget.lazy.items
import androidx.datastore.preferences.core.Preferences
import androidx.datastore.preferences.core.booleanPreferencesKey
import androidx.datastore.preferences.core.stringPreferencesKey
import androidx.datastore.preferences.core.stringSetPreferencesKey
import androidx.glance.layout.fillMaxHeight
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import androidx.glance.action.ActionParameters
import androidx.glance.action.actionParametersOf
import androidx.glance.appwidget.action.ActionCallback
import androidx.glance.appwidget.action.actionRunCallback
import androidx.glance.appwidget.state.updateAppWidgetState
import androidx.glance.currentState
import gitstat.core.Health
import gitstat.core.Repo
import gitstat.core.Snapshot
import gitstat.core.Tree
import gitstat.core.tree

class GitstatWidgetReceiver : GlanceAppWidgetReceiver() {
    override val glanceAppWidget: GlanceAppWidget = GitstatWidget()
}

/**
 * The home-screen widget: a row per repo, red ones first, each with its dot, its name and its
 * tree as a horizontal strip (newest commit at the right, as in gitstat's tray). As many rows
 * as fit, scrolling. A row's tap shows that repo's tree, vertical, a commit per row (a commit's
 * tap opens its whole card under it, the title row's goes back); the rest of the widget opens the app.
 */
class GitstatWidget : GlanceAppWidget() {
    override val sizeMode = SizeMode.Exact

    override suspend fun provideGlance(context: Context, id: GlanceId) {
        val store = Store(context)
        // Hidden repos stay out of the widget too.
        val snap = store.snapshot()?.let { s -> store.hidden.let { h -> if (h.isEmpty()) s else s.copy(repos = s.repos.filter { it.slug !in h }) } }
        val signedIn = store.token != null
        // Read here, outside composition: Glance has no LocalConfiguration, and the widget is
        // drawn again when the theme changes anyway.
        val dark = (context.resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK) ==
            Configuration.UI_MODE_NIGHT_YES
        provideContent { WidgetBody(snap, signedIn, dark, currentState<Preferences>()) }
    }
}

private val bg = ColorProvider(day = Color(0xFFFFFFFF), night = Color(0xFF2B2D31))
internal val text = ColorProvider(day = Color(0xFF1F2328), night = Color(0xFFE8E8EA))
internal val muted = ColorProvider(day = Color(0xFF656D76), night = Color(0xFF9A9CA3))
/** An open commit row's ground: darker than the widget's. */
private val openGround = ColorProvider(day = Color(0xFFE3E6EB), night = Color(0xFF1E1F22))
internal val chip = ColorProvider(day = Color(0xFFEEF0F3), night = Color(0xFF3A3C42))

private fun dot(h: Health) = when (h) {
    Health.RED -> ColorProvider(day = Palette.redLight, night = Palette.redDark)
    Health.GREEN -> ColorProvider(day = Palette.greenLight, night = Palette.greenDark)
    Health.UNKNOWN -> muted
}

/** The widget's side margin. */
internal const val WIDGET_MARGIN = 16
private const val ROW_DP = 30
private const val NAME_DP = 110
private const val STRIP_DP = 22
private const val COMMIT_DP = 32
/** The most commits the repo view lists, light on the launcher's memory. */
private const val MAX_COMMITS = 60

@Composable
private fun WidgetBody(snap: Snapshot?, signedIn: Boolean, dark: Boolean, prefs: Preferences) {
    val open = actionStartActivity<MainActivity>()
    val shown = prefs[SHOWN_REPO]?.let { slug -> snap?.repos?.firstOrNull { it.slug == slug } }

    // A repo's view runs edge to edge, so an open row's ground spans the whole widget; its parts pad themselves.
    val edge = shown != null && signedIn
    Column(GlanceModifier.fillMaxSize().background(bg).cornerRadius(16.dp).padding(horizontal = if (edge) 0.dp else WIDGET_MARGIN.dp, vertical = 14.dp).clickable(open)) {
        if (shown != null && signedIn) {
            RepoView(shown, dark, prefs)
            return@Column
        }
        // The rows need no title: only signing in or the first read say anything here.
        if (signedIn && snap != null) {
            RowsList(snap, dark)
            return@Column
        }
        Row(GlanceModifier.fillMaxWidth().height(40.dp), verticalAlignment = Alignment.CenterVertically) {
            Text("gitstat", style = TextStyle(color = text, fontWeight = FontWeight.Bold, fontSize = 19.sp))
            Spacer(GlanceModifier.defaultWeight())
            val summary = when {
                !signedIn -> "Tap to sign in"
                snap == null -> "Reading…"
                snap.redCount == 0 -> "all merged"
                else -> "${snap.redCount} not merged"
            }
            Text(summary, style = TextStyle(color = muted, fontSize = 15.sp))
        }
    }
}

/** Every repo as a row: its tree as a strip on the left, its name on the right, as on the PC's panel. A tap shows the repo's tree. */
@Composable
private fun RowsList(snap: Snapshot, dark: Boolean) {
    val context = LocalContext.current
    val size = LocalSize.current
    val density = context.resources.displayMetrics.density
    val inks = TreeInks(dark)
    val bgArgb = if (dark) 0xFF2B2D31.toInt() else 0xFFFFFFFF.toInt()
    val stripDp = (size.width.value - 2 * WIDGET_MARGIN - NAME_DP - 8 - 16 - 6).coerceAtLeast(20f)
    // Strips are drawn at most 2 px per dp: sharp enough, and light on the launcher's memory.
    val scale = minOf(density, 2f)
    LazyColumn(GlanceModifier.fillMaxSize().padding(top = 4.dp)) {
        // Stable ids, so a tap always lands on the row it was made on, however the list changes.
        items(snap.sorted(), itemId = { stableId("repo:" + it.slug) }) { repo ->
            Row(
                GlanceModifier.fillMaxWidth().height(ROW_DP.dp)
                    .clickable(actionRunCallback<ShowRepo>(actionParametersOf(SlugKey to repo.slug)), R.drawable.widget_press),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                if (repo.commits.isNotEmpty()) {
                    val bmp = stripBitmap(
                        repo.tree(), inks, bgArgb,
                        (stripDp * scale).toInt(), (STRIP_DP * scale).toInt(), scale,
                    )
                    Image(
                        provider = ImageProvider(bmp),
                        contentDescription = null,
                        contentScale = ContentScale.FillBounds,
                        modifier = GlanceModifier.width(stripDp.dp).height(STRIP_DP.dp),
                    )
                } else {
                    Spacer(GlanceModifier.width(stripDp.dp))
                }
                Spacer(GlanceModifier.width(8.dp))
                RepoMark(repo, dark)
                Spacer(GlanceModifier.width(6.dp))
                Text(
                    repo.name,
                    style = TextStyle(color = text, fontSize = 15.sp, textAlign = TextAlign.Start),
                    maxLines = 1,
                    modifier = GlanceModifier.width(NAME_DP.dp),
                )
            }
        }
    }
}

/**
 * One repo's tree, vertical as in the app, newest at the top: a row per commit with its slice of
 * the tree, its subject and how long ago. A commit's tap opens its card under it, always its
 * whole height, as the app's vertical view opens rows. On the title row, ‹ goes back to the
 * rows and the repo's icon and name open its info (HealthWidget), as the app's header does.
 */
@Composable
private fun RepoView(repo: Repo, dark: Boolean, prefs: Preferences) {
    val context = LocalContext.current
    val density = context.resources.displayMetrics.density
    val inks = TreeInks(dark)
    val bgArgb = if (dark) 0xFF2B2D31.toInt() else 0xFFFFFFFF.toInt()
    val scale = minOf(density, 2f)
    val tree = repo.tree()
    val info = prefs[SHOWN_INFO] == true
    // ‹ goes back a step (from the info to the tree, from the tree to the rows); the repo's
    // icon and name open its info, or shut it.
    RepoHeader(
        repo, dark,
        back = if (info) actionRunCallback<ShowRepo>(actionParametersOf(SlugKey to repo.slug)) else actionRunCallback<ShowRepo>(),
        title = actionRunCallback<ShowRepo>(actionParametersOf(SlugKey to repo.slug, InfoKey to !info)),
    )
    if (info) {
        HealthWidget(repo, dark)
        return
    }
    val sliceDp = sliceWidthDp(tree)
    // About how many characters a line of message holds, for "…" (widget text can't ellipsize itself).
    val perLine = ((LocalSize.current.width.value - 2 * WIDGET_MARGIN - sliceDp - 6) / 7.6f).toInt().coerceAtLeast(10)
    val rows = minOf(repo.commits.size, tree.rows, MAX_COMMITS)
    val opened = prefs[OPEN_COMMITS] ?: emptySet()
    LazyColumn(GlanceModifier.fillMaxSize().padding(top = 2.dp)) {
        items(rows, itemId = { stableId("commit:" + repo.commits[it].id) }) { r ->
            val open = repo.commits[r].id in opened
            CommitRow(repo, r, open, prefs[detailKey(repo.commits[r].id)], RowLook(tree, inks, bgArgb, scale, sliceDp, perLine))
        }
    }
}

/** How [RepoView]'s commit rows are drawn: the tree, its inks and ground, and the slice's and a line's size. */
private class RowLook(val tree: Tree, val inks: TreeInks, val bgArgb: Int, val scale: Float, val sliceDp: Float, val perLine: Int)

/** A commit's row in [RepoView]: its slice of the tree, and its message; open, all of it and its details. */
@Composable
private fun CommitRow(repo: Repo, r: Int, open: Boolean, detail: String?, look: RowLook) {
    val tree = look.tree
    val inks = look.inks
    val bgArgb = look.bgArgb
    val scale = look.scale
    val sliceDp = look.sliceDp
    val perLine = look.perLine
    val commit = repo.commits[r]
    val toggle = actionRunCallback<ToggleCommit>(actionParametersOf(SlugKey to repo.slug, CommitKey to commit.id))
    // An open row stands out on a darker ground.
    val ground = if (open) GlanceModifier.background(openGround) else GlanceModifier
    Row(GlanceModifier.fillMaxWidth().then(ground).clickable(toggle, R.drawable.widget_press).padding(horizontal = WIDGET_MARGIN.dp)) {
        // The tree's slice for this row, and its lines carried on down past its message.
        Column(GlanceModifier.width(sliceDp.dp).fillMaxHeight()) {
            val slice = sliceBitmap(tree, r, inks, bgArgb, (sliceDp * scale).toInt(), (COMMIT_DP * scale).toInt(), scale, open = true, openAbove = r > 0, ring = open)
            Image(
                provider = ImageProvider(slice),
                contentDescription = null,
                contentScale = ContentScale.FillBounds,
                modifier = GlanceModifier.width(sliceDp.dp).height(COMMIT_DP.dp),
            )
            Image(
                provider = ImageProvider(gapBitmap(tree, r, inks, (sliceDp * scale).toInt(), 8, scale)),
                contentDescription = null,
                contentScale = ContentScale.FillBounds,
                modifier = GlanceModifier.width(sliceDp.dp).fillMaxHeight(),
            )
        }
        Spacer(GlanceModifier.width(6.dp))
        // The message, its first line beside the dot; open, all of it, then its id, who, when and size.
        Column(GlanceModifier.defaultWeight().padding(top = 6.dp, bottom = 6.dp)) {
            // Shut, the message's first line; open, all of it.
            val all = if (commit.body.isEmpty()) commit.subject else commit.subject + "\n" + commit.body
            Text(
                if (open) all else oneLine(all, perLine),
                style = TextStyle(color = text, fontSize = 15.sp),
                maxLines = if (open) Int.MAX_VALUE else 1,
            )
            if (open) OpenCommit(repo, r, detail)
        }
    }
}

/**
 * An open commit's details under its message, as the app's vertical view shows them: its id,
 * who and when, and its size, read from GitHub on opening.
 */
@Composable
private fun OpenCommit(repo: Repo, row: Int, detail: String?) {
    val commit = repo.commits[row]
    val parts = detail?.split('|', limit = 4)
    Column(GlanceModifier.fillMaxWidth().padding(top = 2.dp, end = 4.dp)) {
        val meta = commit.id.take(7) + " · " + commit.author.ifEmpty { "someone" } + " · " + WHEN.format(Instant.ofEpochSecond(commit.time))
        Text(meta, style = TextStyle(color = muted, fontSize = 13.sp), modifier = GlanceModifier.padding(top = 2.dp))
        val size = when {
            parts == null -> "Reading…"
            parts[0] == "!" -> "Couldn't read it"
            parts[0].isNotEmpty() -> "+${parts[0]} −${parts[1]}" + (parts[2].toIntOrNull()?.let { " in $it file" + if (it == 1) "" else "s" } ?: "")
            else -> ""
        }
        if (size.isNotEmpty()) Text(size, style = TextStyle(color = muted, fontSize = 13.sp))
    }
}

private val WHEN = DateTimeFormatter.ofPattern("EEE d MMM yyyy, HH:mm").withZone(ZoneId.systemDefault())

/** [message]'s first line, cut to about [perLine] characters, ending in "…" when there's more. */
private fun oneLine(message: String, perLine: Int): String {
    val first = message.substringBefore('\n')
    return when {
        first.length > perLine -> first.take(perLine - 1).trimEnd() + "…"
        first.length < message.length -> "$first…"
        else -> first
    }
}

/** A list item's id from its key: the same key, the same id, across updates. */
private fun stableId(key: String): Long {
    var h = 1125899906842597L
    for (ch in key) h = 31 * h + ch.code
    return h and Long.MAX_VALUE
}

/** The repo view's header band: its ground, set off from the widget's. */
private val band = ColorProvider(day = Color(0xFFF1F3F5), night = Color(0xFF35373D))
/** The back button's circle on the band. */
private val backGround = ColorProvider(day = Color(0xFFFFFFFF), night = Color(0xFF4A4D55))
private const val HEADER_DP = 64
private const val BACK_DP = 44

/**
 * The repo view's header, on a band of its own: a round back button, then the repo's icon and
 * name and how it stands. Everything sits on the band's centre line, and the button's circle
 * has the same inset from the band's left edge as from its top and bottom.
 */
@Composable
private fun RepoHeader(repo: Repo, dark: Boolean, back: androidx.glance.action.Action, title: androidx.glance.action.Action) {
    val inset = (HEADER_DP - BACK_DP) / 2
    Box(GlanceModifier.fillMaxWidth().padding(start = 8.dp, end = 8.dp, top = 6.dp, bottom = 4.dp)) {
        Row(
            GlanceModifier.fillMaxWidth().height(HEADER_DP.dp).cornerRadius((HEADER_DP / 2).dp).background(band)
                .padding(start = inset.dp, end = 16.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Box(
                GlanceModifier.size(BACK_DP.dp).cornerRadius((BACK_DP / 2).dp).background(backGround)
                    .clickable(back, R.drawable.widget_press_round),
                contentAlignment = Alignment.Center,
            ) {
                Image(
                    ImageProvider(R.drawable.widget_back),
                    contentDescription = "Back",
                    colorFilter = androidx.glance.ColorFilter.tint(text),
                    modifier = GlanceModifier.size(24.dp),
                )
            }
            Spacer(GlanceModifier.width(12.dp))
            Row(
                GlanceModifier.defaultWeight().height(HEADER_DP.dp).clickable(title, R.drawable.widget_press),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                RepoMark(repo, dark, 26)
                Spacer(GlanceModifier.width(10.dp))
                Text(
                    repo.name,
                    style = TextStyle(color = text, fontWeight = FontWeight.Bold, fontSize = 21.sp),
                    maxLines = 1,
                    modifier = GlanceModifier.defaultWeight(),
                )
                Spacer(GlanceModifier.width(8.dp))
                val unmerged = repo.branches.count { it.hanging }
                Text(
                    if (unmerged > 0) "$unmerged not merged" else "all merged",
                    style = TextStyle(color = muted, fontSize = 15.sp),
                    maxLines = 1,
                )
            }
        }
    }
}

/** The repo's icon in its status colour, or its dot when it has none. */
@Composable
private fun RepoMark(repo: Repo, dark: Boolean, dp: Int = 16) {
    val density = LocalContext.current.resources.displayMetrics.density
    val tone = when (repo.health) {
        Health.RED -> if (dark) Palette.redDark else Palette.redLight
        Health.GREEN -> if (dark) Palette.greenDark else Palette.greenLight
        Health.UNKNOWN -> if (dark) Color(0xFF9A9CA3) else Color(0xFF656D76)
    }
    val icon = RepoIcons.bitmap(repo, tone.toArgb(), (dp * density).toInt())
    if (icon != null) {
        Image(ImageProvider(icon), contentDescription = null, modifier = GlanceModifier.size(dp.dp))
    } else {
        Box(GlanceModifier.size(dp.dp), contentAlignment = Alignment.Center) {
            Box(GlanceModifier.size((dp * 5 / 8).dp).cornerRadius((dp * 5 / 16).dp).background(dot(repo.health))) {}
        }
    }
}

/** The repo the widget shows as a tree, by slug; none for the rows. */
private val SHOWN_REPO = stringPreferencesKey("repo")
private val SlugKey = ActionParameters.Key<String>("slug")
private val InfoKey = ActionParameters.Key<Boolean>("info")

/** Whether the repo view shows the repo's info rather than its tree. */
private val SHOWN_INFO = booleanPreferencesKey("info")

/** A row's tap shows its repo's tree; the title row's tap (no slug) goes back to the rows. */
class ShowRepo : ActionCallback {
    override suspend fun onAction(context: Context, glanceId: GlanceId, parameters: ActionParameters) {
        val slug = parameters[SlugKey]
        updateAppWidgetState(context, glanceId) { p ->
            // Another repo, or back to the rows, starts with its commits shut.
            if (slug != p[SHOWN_REPO]) p.remove(OPEN_COMMITS)
            if (slug == null) p.remove(SHOWN_REPO) else p[SHOWN_REPO] = slug
            p[SHOWN_INFO] = parameters[InfoKey] ?: false
        }
        GitstatWidget().update(context, glanceId)
    }
}

/** The commits open in the widget's repo view, by id. */
private val OPEN_COMMITS = stringSetPreferencesKey("open")
private val CommitKey = ActionParameters.Key<String>("commit")

/** A commit's detail as read for the widget: "additions|deletions|files|message", or "!" when it couldn't be read. */
private fun detailKey(id: String) = stringPreferencesKey("detail:$id")

/** A commit's tap opens it under its row, reading its message the first time, or closes it. */
class ToggleCommit : ActionCallback {
    override suspend fun onAction(context: Context, glanceId: GlanceId, parameters: ActionParameters) {
        val id = parameters[CommitKey] ?: return
        val slug = parameters[SlugKey] ?: return
        var opening = false
        var known = false
        updateAppWidgetState(context, glanceId) { p ->
            val open = p[OPEN_COMMITS] ?: emptySet()
            opening = id !in open
            p[OPEN_COMMITS] = if (opening) open + id else open - id
            known = p[detailKey(id)]?.startsWith("!") == false
        }
        GitstatWidget().update(context, glanceId)
        if (!opening || known) return
        val repo = Store(context).snapshot()?.repos?.firstOrNull { it.slug == slug } ?: return
        val read = Hub.commit(context, repo, id).getOrNull()
        val detail = read?.let { "${it.additions ?: ""}|${it.deletions ?: ""}|${it.files ?: ""}|${it.message}" } ?: "!"
        updateAppWidgetState(context, glanceId) { p -> p[detailKey(id)] = detail }
        GitstatWidget().update(context, glanceId)
    }
}
