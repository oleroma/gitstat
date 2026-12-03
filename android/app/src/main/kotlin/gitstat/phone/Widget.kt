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
        val snap = store.snapshot()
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
internal val chip = ColorProvider(day = Color(0xFFEEF0F3), night = Color(0xFF3A3C42))

private fun dot(h: Health) = when (h) {
    Health.RED -> ColorProvider(day = Palette.redLight, night = Palette.redDark)
    Health.GREEN -> ColorProvider(day = Palette.greenLight, night = Palette.greenDark)
    Health.UNKNOWN -> muted
}

private const val ROW_DP = 26
private const val NAME_DP = 96
private const val STRIP_DP = 22
private const val COMMIT_DP = 28
/** The most commits the repo view lists, light on the launcher's memory. */
private const val MAX_COMMITS = 60

@Composable
private fun WidgetBody(snap: Snapshot?, signedIn: Boolean, dark: Boolean, prefs: Preferences) {
    val open = actionStartActivity<MainActivity>()
    val shown = prefs[SHOWN_REPO]?.let { slug -> snap?.repos?.firstOrNull { it.slug == slug } }

    Column(GlanceModifier.fillMaxSize().background(bg).cornerRadius(16.dp).padding(10.dp).clickable(open)) {
        if (shown != null && signedIn) {
            RepoView(shown, dark, prefs)
            return@Column
        }
        Row(GlanceModifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Text("gitstat", style = TextStyle(color = text, fontWeight = FontWeight.Bold, fontSize = 14.sp))
            Spacer(GlanceModifier.defaultWeight())
            val summary = when {
                !signedIn -> "Tap to sign in"
                snap == null -> "Reading…"
                snap.redCount == 0 -> "all merged"
                else -> "${snap.redCount} not merged"
            }
            Text(summary, style = TextStyle(color = muted, fontSize = 12.sp))
        }
        if (snap == null || !signedIn) return@Column
        RowsList(snap, dark)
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
    val stripDp = (size.width.value - 20 - NAME_DP - 8 - 16 - 6).coerceAtLeast(20f)
    // Strips are drawn at most 2 px per dp: sharp enough, and light on the launcher's memory.
    val scale = minOf(density, 2f)
    LazyColumn(GlanceModifier.fillMaxSize().padding(top = 4.dp)) {
        items(snap.sorted()) { repo ->
            Row(
                GlanceModifier.fillMaxWidth().height(ROW_DP.dp)
                    .clickable(actionRunCallback<ShowRepo>(actionParametersOf(SlugKey to repo.slug))),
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
                    style = TextStyle(color = text, fontSize = 13.sp, textAlign = TextAlign.Start),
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
    val rows = minOf(repo.commits.size, tree.rows, MAX_COMMITS)
    val opened = prefs[OPEN_COMMITS] ?: emptySet()
    LazyColumn(GlanceModifier.fillMaxSize().padding(top = 2.dp)) {
        items(rows) { r ->
            val commit = repo.commits[r]
            val open = commit.id in opened
            val above = r > 0 && repo.commits[r - 1].id in opened
            val toggle = actionRunCallback<ToggleCommit>(actionParametersOf(SlugKey to repo.slug, CommitKey to commit.id))
            Row(GlanceModifier.fillMaxWidth().clickable(toggle)) {
                // The tree's slice for this row, and its lines carried on past an open commit's card.
                Column(GlanceModifier.width(sliceDp.dp).fillMaxHeight()) {
                    val slice = sliceBitmap(tree, r, inks, bgArgb, (sliceDp * scale).toInt(), (COMMIT_DP * scale).toInt(), scale, open, above)
                    Image(
                        provider = ImageProvider(slice),
                        contentDescription = null,
                        contentScale = ContentScale.FillBounds,
                        modifier = GlanceModifier.width(sliceDp.dp).height(COMMIT_DP.dp),
                    )
                    if (open) {
                        Image(
                            provider = ImageProvider(gapBitmap(tree, r, inks, (sliceDp * scale).toInt(), 8, scale)),
                            contentDescription = null,
                            contentScale = ContentScale.FillBounds,
                            modifier = GlanceModifier.width(sliceDp.dp).fillMaxHeight(),
                        )
                    }
                }
                Spacer(GlanceModifier.width(6.dp))
                Column(GlanceModifier.defaultWeight()) {
                    if (open) {
                        // Open, the subject shows whole, its first line beside the dot, and the card goes on under it.
                        Text(
                            commit.subject,
                            style = TextStyle(color = text, fontSize = 13.sp, fontWeight = FontWeight.Bold),
                            modifier = GlanceModifier.padding(top = 6.dp),
                        )
                    } else {
                        Row(GlanceModifier.fillMaxWidth().height(COMMIT_DP.dp), verticalAlignment = Alignment.CenterVertically) {
                            Text(
                                commit.subject,
                                style = TextStyle(color = text, fontSize = 13.sp),
                                maxLines = 1,
                                modifier = GlanceModifier.defaultWeight(),
                            )
                            Spacer(GlanceModifier.width(6.dp))
                            Text(ago(commit.time * 1000), style = TextStyle(color = muted, fontSize = 11.sp), maxLines = 1)
                        }
                    }
                    if (open) OpenCommit(repo, r, prefs[detailKey(commit.id)])
                }
            }
        }
    }
}

/**
 * An open commit's card under its subject, the whole of it as the app's vertical view shows it:
 * the rest of its message, then its id, who and when, and its size, read from GitHub on opening.
 */
@Composable
private fun OpenCommit(repo: Repo, row: Int, detail: String?) {
    val commit = repo.commits[row]
    val parts = detail?.split('|', limit = 4)
    val message = parts?.getOrNull(3)
    val body = message?.substringAfter('\n', "")?.trim().orEmpty()
    Column(GlanceModifier.fillMaxWidth().padding(bottom = 8.dp, end = 4.dp)) {
        if (body.isNotEmpty()) Text(body, style = TextStyle(color = text, fontSize = 12.sp))
        val meta = commit.id.take(7) + " · " + commit.author.ifEmpty { "someone" } + " · " + WHEN.format(Instant.ofEpochSecond(commit.time))
        Text(meta, style = TextStyle(color = muted, fontSize = 11.sp), modifier = GlanceModifier.padding(top = 2.dp))
        val size = when {
            parts == null -> "Reading…"
            parts[0] == "!" -> "Couldn't read it"
            parts[0].isNotEmpty() -> "+${parts[0]} −${parts[1]}" + (parts[2].toIntOrNull()?.let { " in $it file" + if (it == 1) "" else "s" } ?: "")
            else -> ""
        }
        if (size.isNotEmpty()) Text(size, style = TextStyle(color = muted, fontSize = 11.sp))
    }
}

private val WHEN = DateTimeFormatter.ofPattern("EEE d MMM yyyy, HH:mm").withZone(ZoneId.systemDefault())

/** The repo view's title row: ‹, then the repo's icon and name and how it stands. */
@Composable
private fun RepoHeader(repo: Repo, dark: Boolean, back: androidx.glance.action.Action, title: androidx.glance.action.Action) {
    Row(GlanceModifier.fillMaxWidth().height(28.dp), verticalAlignment = Alignment.CenterVertically) {
        Box(
            GlanceModifier.width(30.dp).height(26.dp).cornerRadius(8.dp).background(chip).clickable(back),
            contentAlignment = Alignment.Center,
        ) {
            Text("‹", style = TextStyle(color = text, fontSize = 18.sp, fontWeight = FontWeight.Bold))
        }
        Spacer(GlanceModifier.width(8.dp))
        Row(GlanceModifier.defaultWeight().height(28.dp).clickable(title), verticalAlignment = Alignment.CenterVertically) {
            RepoMark(repo, dark)
            Spacer(GlanceModifier.width(6.dp))
            Text(
                repo.name,
                style = TextStyle(color = text, fontWeight = FontWeight.Bold, fontSize = 14.sp),
                maxLines = 1,
                modifier = GlanceModifier.defaultWeight(),
            )
            val unmerged = repo.branches.count { it.hanging }
            Text(
                if (unmerged > 0) "$unmerged not merged" else "all merged",
                style = TextStyle(color = muted, fontSize = 12.sp),
            )
        }
    }
}

/** The repo's icon in its status colour, or its dot when it has none. */
@Composable
private fun RepoMark(repo: Repo, dark: Boolean) {
    val density = LocalContext.current.resources.displayMetrics.density
    val tone = when (repo.health) {
        Health.RED -> if (dark) Palette.redDark else Palette.redLight
        Health.GREEN -> if (dark) Palette.greenDark else Palette.greenLight
        Health.UNKNOWN -> if (dark) Color(0xFF9A9CA3) else Color(0xFF656D76)
    }
    val icon = RepoIcons.bitmap(repo, tone.toArgb(), (16 * density).toInt())
    if (icon != null) {
        Image(ImageProvider(icon), contentDescription = null, modifier = GlanceModifier.size(16.dp))
    } else {
        Box(GlanceModifier.size(16.dp), contentAlignment = Alignment.Center) {
            Box(GlanceModifier.size(10.dp).cornerRadius(5.dp).background(dot(repo.health))) {}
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
