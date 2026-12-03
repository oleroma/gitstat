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
import android.content.Intent
import android.net.Uri
import androidx.datastore.preferences.core.Preferences
import androidx.datastore.preferences.core.stringPreferencesKey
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
 * tap opens it on its own, the title row's goes back); the rest of the widget opens the app.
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
private val text = ColorProvider(day = Color(0xFF1F2328), night = Color(0xFFE8E8EA))
private val muted = ColorProvider(day = Color(0xFF656D76), night = Color(0xFF9A9CA3))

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
            RepoView(shown, dark)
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
 * the tree, its subject and how long ago. A commit's tap opens it on its own (CommitActivity);
 * a tap on the title row, the repo's icon and name, goes back to the rows.
 */
@Composable
private fun RepoView(repo: Repo, dark: Boolean) {
    val context = LocalContext.current
    val density = context.resources.displayMetrics.density
    val inks = TreeInks(dark)
    val bgArgb = if (dark) 0xFF2B2D31.toInt() else 0xFFFFFFFF.toInt()
    val scale = minOf(density, 2f)
    val tree = repo.tree()
    val back = actionRunCallback<ShowRepo>()
    Row(
        GlanceModifier.fillMaxWidth().height(24.dp).clickable(back),
        verticalAlignment = Alignment.CenterVertically,
    ) {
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
            if (unmerged > 0) "$unmerged not merged" else "${repo.commits.size} commits",
            style = TextStyle(color = muted, fontSize = 12.sp),
        )
    }
    val sliceDp = sliceWidthDp(tree)
    val rows = minOf(repo.commits.size, tree.rows, MAX_COMMITS)
    LazyColumn(GlanceModifier.fillMaxSize().padding(top = 2.dp)) {
        items(rows) { r ->
            val commit = repo.commits[r]
            val show = Intent(context, CommitActivity::class.java)
                .putExtra(CommitActivity.SLUG, repo.slug)
                .putExtra(CommitActivity.COMMIT, commit.id)
                .setData(Uri.parse("gitstat://commit/${repo.slug}/${commit.id}"))
            Row(
                GlanceModifier.fillMaxWidth().height(COMMIT_DP.dp).clickable(actionStartActivity(show)),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                val bmp = sliceBitmap(tree, r, inks, bgArgb, (sliceDp * scale).toInt(), (COMMIT_DP * scale).toInt(), scale)
                Image(
                    provider = ImageProvider(bmp),
                    contentDescription = null,
                    contentScale = ContentScale.FillBounds,
                    modifier = GlanceModifier.width(sliceDp.dp).height(COMMIT_DP.dp),
                )
                Spacer(GlanceModifier.width(6.dp))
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

/** A row's tap shows its repo's tree; the title row's tap (no slug) goes back to the rows. */
class ShowRepo : ActionCallback {
    override suspend fun onAction(context: Context, glanceId: GlanceId, parameters: ActionParameters) {
        val slug = parameters[SlugKey]
        updateAppWidgetState(context, glanceId) { p ->
            if (slug == null) p.remove(SHOWN_REPO) else p[SHOWN_REPO] = slug
        }
        GitstatWidget().update(context, glanceId)
    }
}
