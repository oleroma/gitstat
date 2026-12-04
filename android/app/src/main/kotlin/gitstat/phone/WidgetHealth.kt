package gitstat.phone

import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.RectF
import android.net.Uri
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.glance.GlanceModifier
import androidx.glance.Image
import androidx.glance.ImageProvider
import androidx.glance.LocalContext
import androidx.glance.LocalSize
import androidx.glance.action.clickable
import androidx.glance.appwidget.action.actionStartActivity
import androidx.glance.appwidget.lazy.LazyColumn
import androidx.glance.appwidget.lazy.LazyListScope
import androidx.glance.unit.ColorProvider
import androidx.glance.layout.Alignment
import androidx.glance.layout.Column
import androidx.glance.layout.ContentScale
import androidx.glance.layout.Row
import androidx.glance.layout.Spacer
import androidx.glance.layout.fillMaxSize
import androidx.glance.layout.fillMaxWidth
import androidx.glance.layout.height
import androidx.glance.layout.padding
import androidx.glance.layout.width
import androidx.glance.text.FontWeight
import androidx.glance.text.Text
import androidx.glance.text.TextStyle
import gitstat.core.Checks
import gitstat.core.Fate
import gitstat.core.HEALTH_DAYS
import gitstat.core.HEALTH_NAMES
import gitstat.core.Repo
import gitstat.core.RepoHealth

/**
 * The widget's repo info, what the repo's name opens: the app's health view (HealthView.kt)
 * as widget rows: open pull requests (a tap opens one on GitHub), branches by fate, the last
 * 30 days' commits, and how the default branch stands.
 */
@Composable
fun HealthWidget(repo: Repo, dark: Boolean) {
    val context = LocalContext.current
    val size = LocalSize.current
    val density = minOf(context.resources.displayMetrics.density, 2f)
    val h = RepoHealth.of(repo, System.currentTimeMillis() / 1000)
    val ink = HealthInks(dark)
    val tones = mapOf(Fate.MERGED to ink.purple, Fate.IN_REVIEW to ink.green, Fate.HANGING to ink.red)
    val widthDp = (size.width.value - 2 * WIDGET_MARGIN).coerceAtLeast(40f)
    val px = WidgetPx(widthDp, density)

    LazyColumn(GlanceModifier.fillMaxSize().padding(start = WIDGET_MARGIN.dp, end = WIDGET_MARGIN.dp, top = 4.dp)) {
        prItems(h, ink)
        branchItems(repo, h, tones, px)
        activityItems(h, ink, px)
        defaultBranchItems(repo, h, ink)
    }
}


/** The widget info's tones, light or dark. */
private class HealthInks(dark: Boolean) {
    val purple = if (dark) Palette.purpleDark else Palette.purpleLight
    val green = if (dark) Palette.greenDark else Palette.greenLight
    val red = if (dark) Palette.redDark else Palette.redLight
    val amber = if (dark) Palette.amberDark else Palette.amberLight
    val border = if (dark) Color(0xFF3A3C42) else Color(0xFFDCDFE5)
}

/** How wide the widget info's bars are, dp, and the screen's px per dp (at most 2). */
private class WidgetPx(val widthDp: Float, val density: Float)

/** Opens [url] in the browser. */
private fun open(url: String) = actionStartActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url)))

/** The open pull requests: a tap opens one on GitHub. */
private fun LazyListScope.prItems(h: RepoHealth, ink: HealthInks) {
    val green = ink.green
    val border = ink.border
    item { Heading("Pull requests") }
    if (h.prs.isEmpty()) item { Line("No open pull requests") }
    for (p in h.prs) {
        item {
            Column(GlanceModifier.fillMaxWidth().padding(vertical = 3.dp).clickable(open(p.pr.url), R.drawable.widget_press)) {
                Text("#${p.pr.number} ${p.pr.title}", style = TextStyle(color = text, fontSize = 15.sp, fontWeight = FontWeight.Bold), maxLines = 2)
                val tag = listOfNotNull(
                    if (p.pr.draft) "Draft" else "Open",
                    p.ahead?.let { "+$it commit" + if (it == 1) "" else "s" },
                    p.pr.headBranch,
                ).joinToString(" · ")
                Text(tag, style = TextStyle(color = ColorProvider(if (p.pr.draft) border else green), fontSize = 13.sp), maxLines = 1)
            }
        }
    }
}

/** The branches by fate: one bar of them all, then each fate's count and its newest names. */
private fun LazyListScope.branchItems(repo: Repo, h: RepoHealth, tones: Map<Fate, Color>, px: WidgetPx) {
    val widthDp = px.widthDp
    val density = px.density
    item { Heading("Branches") }
    val total = h.fates.values.sumOf { it.size }
    if (total == 0) {
        item { Line("Only ${repo.defaultBranch}") }
    } else {
        item {
            val bar = fateBitmap(Fate.entries.map { (h.fates[it]?.size ?: 0) to tones.getValue(it).toArgb() }, (widthDp * density).toInt(), (8 * density).toInt(), 4 * density)
            Image(ImageProvider(bar), contentDescription = null, contentScale = ContentScale.FillBounds, modifier = GlanceModifier.width(widthDp.dp).height(8.dp))
        }
        for (f in Fate.entries) {
            val list = h.fates[f].orEmpty()
            if (list.isEmpty()) continue
            item {
                Row(GlanceModifier.padding(top = 3.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text("●", style = TextStyle(color = ColorProvider(tones.getValue(f)), fontSize = 13.sp))
                    Spacer(GlanceModifier.width(6.dp))
                    Text("${list.size} ${f.words}", style = TextStyle(color = text, fontSize = 15.sp))
                }
            }
            // Merged ones are done with: their names matter least.
            val shown = if (f == Fate.MERGED) 0 else HEALTH_NAMES
            for (b in list.take(shown)) {
                item {
                    val parts = listOfNotNull(b.name, ago(b.committedAt).takeIf { it.isNotEmpty() }, "+${b.notInMain}", b.pr?.let { "PR #${it.number}" })
                    Text(
                        parts.joinToString(" · "),
                        style = TextStyle(color = muted, fontSize = 14.sp),
                        maxLines = 1,
                        modifier = GlanceModifier.padding(start = 16.dp).clickable(open(b.url), R.drawable.widget_press),
                    )
                }
            }
            if (shown > 0 && list.size > shown) item { Line("and ${list.size - shown} more", indent = true) }
        }
    }
}

/** The last 30 days' commits, a bar a day. */
private fun LazyListScope.activityItems(h: RepoHealth, ink: HealthInks, px: WidgetPx) {
    val widthDp = px.widthDp
    val density = px.density
    val green = ink.green
    val border = ink.border
    item { Heading("Activity") }
    item {
        val bars = activityBitmap(h.days, green.toArgb(), border.toArgb(), (widthDp * density).toInt(), (40 * density).toInt(), density)
        Image(ImageProvider(bars), contentDescription = null, contentScale = ContentScale.FillBounds, modifier = GlanceModifier.width(widthDp.dp).height(40.dp))
    }
    item {
        Row(GlanceModifier.fillMaxWidth()) {
            Text("${HEALTH_DAYS}d ago", style = TextStyle(color = muted, fontSize = 13.sp), modifier = GlanceModifier.defaultWeight())
            Text("today", style = TextStyle(color = muted, fontSize = 13.sp))
        }
    }
    item { Line(h.activityWords()) }
    if (h.newest > 0) item { Line("Newest commit on any branch ${ago(h.newest * 1000)}") }
}

/** How the default branch stands: its checks, last push and the branches behind it. */
private fun LazyListScope.defaultBranchItems(repo: Repo, h: RepoHealth, ink: HealthInks) {
    val green = ink.green
    val red = ink.red
    val amber = ink.amber
    item { Heading(repo.defaultBranch) }
    item {
        val (words, tone) = when (repo.checksState) {
            Checks.PASSING -> "Checks passing" to green
            Checks.FAILING -> "Checks failing" to red
            Checks.PENDING -> "Checks running" to amber
            Checks.NONE -> "No checks" to null
        }
        Text(words, style = TextStyle(color = tone?.let { ColorProvider(it) } ?: muted, fontSize = 15.sp))
    }
    ago(repo.pushedAt).takeIf { it.isNotEmpty() }?.let { item { Line("Pushed $it") } }
    if (h.behind.isNotEmpty()) {
        item {
            Text(
                "${branchCount(h.behind.size)} behind ${repo.defaultBranch}: " + h.behind.joinToString(", ") { "${it.name} (${it.mainAhead})" },
                style = TextStyle(color = ColorProvider(amber), fontSize = 14.sp),
            )
        }
    }
    item {
        Text(
            "Open on GitHub ↗",
            style = TextStyle(color = ColorProvider(Color(0xFF3D7BE0)), fontSize = 15.sp),
            modifier = GlanceModifier.padding(vertical = 6.dp).clickable(open(repo.url), R.drawable.widget_press),
        )
    }
}

@Composable
private fun Heading(title: String) {
    Text(
        title.uppercase(),
        style = TextStyle(color = muted, fontSize = 13.sp, fontWeight = FontWeight.Bold),
        modifier = GlanceModifier.padding(top = 10.dp, bottom = 3.dp),
    )
}

@Composable
private fun Line(words: String, indent: Boolean = false) {
    Text(words, style = TextStyle(color = muted, fontSize = 14.sp), modifier = GlanceModifier.padding(start = if (indent) 16.dp else 0.dp))
}

/** The fates side by side in one rounded bar: each (count, colour), in order. */
private fun fateBitmap(parts: List<Pair<Int, Int>>, w: Int, h: Int, radius: Float): Bitmap {
    val bmp = Bitmap.createBitmap(w.coerceAtLeast(1), h.coerceAtLeast(1), Bitmap.Config.ARGB_8888)
    val c = Canvas(bmp)
    val total = parts.sumOf { it.first }.coerceAtLeast(1)
    val clip = android.graphics.Path().apply { addRoundRect(RectF(0f, 0f, w.toFloat(), h.toFloat()), radius, radius, android.graphics.Path.Direction.CW) }
    c.clipPath(clip)
    val paint = Paint()
    var x = 0f
    for ((n, color) in parts) {
        if (n == 0) continue
        val pw = w.toFloat() * n / total
        paint.color = color
        c.drawRect(x, 0f, x + pw, h.toFloat(), paint)
        x += pw
    }
    return bmp
}

/** A bar per day, oldest at the left, as the PC's activity chart. */
private fun activityBitmap(days: IntArray, bar: Int, empty: Int, w: Int, h: Int, density: Float): Bitmap {
    val bmp = Bitmap.createBitmap(w.coerceAtLeast(1), h.coerceAtLeast(1), Bitmap.Config.ARGB_8888)
    val c = Canvas(bmp)
    val most = (days.maxOrNull() ?: 0).coerceAtLeast(1)
    val gap = 2f * density
    val bw = (w - gap * (days.size - 1)) / days.size
    val paint = Paint(Paint.ANTI_ALIAS_FLAG)
    for ((i, n) in days.withIndex()) {
        val bh = if (n == 0) 2f * density else maxOf(h.toFloat() * n / most, 4f * density)
        paint.color = if (n == 0) empty else bar
        val x = i * (bw + gap)
        c.drawRoundRect(RectF(x, h - bh, x + bw, h.toFloat()), 2f * density, 2f * density, paint)
    }
    return bmp
}
