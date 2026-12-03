package gitstat.phone

import android.appwidget.AppWidgetManager
import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Path
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.datastore.preferences.core.Preferences
import androidx.datastore.preferences.core.intPreferencesKey
import androidx.datastore.preferences.core.stringPreferencesKey
import androidx.datastore.preferences.core.stringSetPreferencesKey
import androidx.glance.GlanceId
import androidx.glance.action.ActionParameters
import androidx.glance.appwidget.GlanceAppWidgetManager
import androidx.glance.appwidget.action.ActionCallback
import androidx.glance.appwidget.state.getAppWidgetState
import androidx.glance.appwidget.state.updateAppWidgetState
import androidx.glance.state.PreferencesGlanceStateDefinition
import gitstat.core.Level
import gitstat.core.Scale
import gitstat.core.Slots
import gitstat.core.Tree
import gitstat.core.slotWords
import kotlinx.coroutines.launch
import kotlin.math.ceil

/*
 * The widget's timelines: a tapped row opens into its commits laid side by side, a slot per
 * commit, hour, day, week, month or year (the level picked in the widget's settings), every
 * open row on the same slots so they line up by time. A widget can't be swiped sideways (the
 * launcher pages on that), so ‹ and › page the open rows through time together.
 */

/** The repos whose rows are open, by slug. */
val OPEN_ROWS = stringSetPreferencesKey("open")

/** How many strip widths the open rows are paged into the past. */
val PAGE = intPreferencesKey("page")

/** The open rows' level, by name. */
val LEVEL = stringPreferencesKey("level")

val SlugKey = ActionParameters.Key<String>("slug")
val StepKey = ActionParameters.Key<Int>("step")

fun Preferences.level(): Level = this[LEVEL]?.let { n -> Level.entries.firstOrNull { it.name == n } } ?: Level.DAY

/** A tap on a row opens its timeline, or closes it. */
class ToggleTimeline : ActionCallback {
    override suspend fun onAction(context: Context, glanceId: GlanceId, parameters: ActionParameters) {
        val slug = parameters[SlugKey] ?: return
        updateAppWidgetState(context, glanceId) { p ->
            val open = p[OPEN_ROWS] ?: emptySet()
            val now = if (slug in open) open - slug else open + slug
            p[OPEN_ROWS] = now
            if (now.isEmpty()) p[PAGE] = 0
        }
        GitstatWidget().update(context, glanceId)
    }
}

/** ‹ pages the open rows a strip width into the past, › back towards now. */
class PageTimeline : ActionCallback {
    override suspend fun onAction(context: Context, glanceId: GlanceId, parameters: ActionParameters) {
        val step = parameters[StepKey] ?: return
        updateAppWidgetState(context, glanceId) { p -> p[PAGE] = ((p[PAGE] ?: 0) + step).coerceAtLeast(0) }
        GitstatWidget().update(context, glanceId)
    }
}

/** Where the open rows are paged to: the slots they share, how many fit a strip, and the page. */
class Paging(val slots: Slots, val per: Int, val page: Int) {
    val pages: Int get() = ceil(slots.starts.size / per.toDouble()).toInt().coerceAtLeast(1)
    val older: Boolean get() = page < pages - 1
    val newer: Boolean get() = page > 0

    fun scale(slot: Float) = Scale(1.0, page.toDouble() * per * slot, 0.0, pad = 0f, slot = slot, slots = slots)
}

/** How wide a slot is, in dp: room for "Wed 30" or "12:34". */
const val WIDGET_SLOT_DP = 40f

/** The label band over an open row's tree: the span line, then the slot line. */
const val WIDGET_LABELS_DP = 24f

/**
 * An open row as a bitmap: its slots' labels on top (the span, such as "Dec 2025", where it
 * changes, then each slot's own) and its tree below, every commit in its slot. Commits sharing
 * a slot and a lane show as one dot with their count beside it.
 */
fun timelineBitmap(
    tree: Tree,
    moments: List<Double>,
    scale: Scale,
    inks: TreeInks,
    bg: Int,
    text: Int,
    muted: Int,
    widthPx: Int,
    heightPx: Int,
    density: Float,
    offset: Long,
): Bitmap {
    val bmp = Bitmap.createBitmap(widthPx.coerceAtLeast(1), heightPx.coerceAtLeast(1), Bitmap.Config.ARGB_8888)
    val c = Canvas(bmp)
    val slots = scale.slots ?: return bmp
    val slot = scale.slot
    val right = widthPx.toFloat()
    val labels = WIDGET_LABELS_DP * density
    val small = Paint(Paint.ANTI_ALIAS_FLAG).apply { textSize = 8.5f * density; color = muted }
    val label = Paint(Paint.ANTI_ALIAS_FLAG).apply { textSize = 9.5f * density; color = text }
    val rule = Paint().apply { color = muted; alpha = 50; strokeWidth = density }

    // The slots on show, left to right, and their labels.
    val shown = slots.starts.indices.map { it to scale.x(right, slots.starts[it]) }
        .filter { (_, x) -> x > -slot && x < right + slot }
    var lastKey: Long? = null
    val spans = mutableListOf<Pair<Float, String>>()
    for ((i, x) in shown) {
        val (words, key, span) = slotWords(slots.level, slots.starts[i], offset)
        val left = x - slot / 2
        if (left > 0f) c.drawLine(left, labels, left, heightPx.toFloat(), rule)
        val w = label.measureText(words)
        c.save()
        c.clipRect(left, 0f, left + slot, labels)
        c.drawText(words, x - minOf(w, slot - 2 * density) / 2, labels - 4f * density, label)
        c.restore()
        if (key != lastKey && span.isNotEmpty()) spans += left.coerceAtLeast(0f) to span
        lastKey = key
    }
    spans.forEachIndexed { k, (x, words) ->
        val end = spans.getOrNull(k + 1)?.first ?: right
        c.save()
        c.clipRect(x, 0f, end - 2f * density, labels)
        c.drawText(words, x + 2f * density, 9f * density, small)
        c.restore()
    }

    // The tree, in the band under the labels.
    val lane = 4.5f * density
    val dot = 2.8f * density
    val mid = labels + (heightPx - labels) / 2f
    val lanes = ((((heightPx - labels) / 2f - dot - density) / lane).toInt() * 2 + 1).coerceIn(1, MAX_LANES)
    val n = moments.size
    val xs = FloatArray(tree.rows) { r ->
        if (r < n) scale.x(right, moments[r]) else if (n > 0) scale.x(right, moments[n - 1]) - slot * (r + 1 - n) else right
    }
    fun x(r: Float): Float {
        val i = r.toInt().coerceIn(0, (xs.size - 1).coerceAtLeast(0))
        if (xs.isEmpty()) return right
        val j = (i + 1).coerceAtMost(xs.size - 1)
        val f = r - i
        return xs[i] + (xs[j] - xs[i]) * f
    }
    fun y(l: Float): Float {
        val m = l.coerceAtMost((lanes - 1).toFloat())
        val k = ceil(m / 2f)
        return if (m.toInt() % 2 == 1) mid - k * lane else mid + k * lane
    }
    val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeWidth = 1.4f * density
        strokeCap = Paint.Cap.ROUND
    }
    val path = Path()
    for (e in tree.edges) {
        paint.color = inks.edge(tree, e)
        for (s in Tree.segments(e, tree.rows)) {
            val x1 = x(s.row1)
            val x2 = x(s.row2)
            if (x1 < 0f && x2 < 0f || x1 > right && x2 > right) continue
            val y1 = y(s.lane1)
            val y2 = y(s.lane2)
            path.reset()
            path.moveTo(x1, y1)
            if (s.curve && y1 != y2) {
                val xm = (x1 + x2) / 2
                path.cubicTo(xm, y1, xm, y2, x2, y2)
            } else {
                path.lineTo(x2, y2)
            }
            c.drawPath(path, paint)
        }
    }
    val fill = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.FILL }
    val counts = HashMap<Pair<Int, Int>, Int>()
    for (row in 0 until tree.rows) {
        val cx = xs[row]
        if (cx < -dot || cx > right + dot) continue
        val node = tree.nodes[row]
        val key = Math.round(cx) to node.lane
        counts[key] = (counts[key] ?: 0) + 1
        val cy = y(node.lane.toFloat())
        fill.color = inks.node(tree, row)
        c.drawCircle(cx, cy, dot, fill)
        if (node.merge) {
            fill.color = bg
            c.drawCircle(cx, cy, dot * 0.45f, fill)
        }
    }
    for ((key, count) in counts) {
        if (count < 2) continue
        c.drawText(count.toString(), key.first + dot + 2f * density, y(key.second.toFloat()) + 3f * density, small)
    }
    return bmp
}

/** The widget's settings: which level its open rows lay their commits out in. */
class WidgetSettingsActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        val id = intent.getIntExtra(AppWidgetManager.EXTRA_APPWIDGET_ID, AppWidgetManager.INVALID_APPWIDGET_ID)
        if (id == AppWidgetManager.INVALID_APPWIDGET_ID) {
            finish()
            return
        }
        // Placing the widget keeps it even if this closes unanswered: the level has a default.
        setResult(RESULT_OK, android.content.Intent().putExtra(AppWidgetManager.EXTRA_APPWIDGET_ID, id))
        setContent { GitstatTheme { Settings(id) } }
    }

    @Composable
    private fun Settings(id: Int) {
        val c = LocalColors.current
        val scope = rememberCoroutineScope()
        val manager = remember { GlanceAppWidgetManager(this) }
        var level by remember { mutableStateOf<Level?>(null) }
        androidx.compose.runtime.LaunchedEffect(id) {
            val glance = runCatching { manager.getGlanceIdBy(id) }.getOrNull()
            level = glance?.let { getAppWidgetState(this@WidgetSettingsActivity, PreferencesGlanceStateDefinition, it).level() } ?: Level.DAY
        }
        Column(Modifier.fillMaxSize().background(c.bg).safeDrawingPadding().padding(20.dp)) {
            Text("Widget timelines", color = c.text, fontSize = 20.sp, fontWeight = FontWeight.Bold)
            Spacer(Modifier.size(6.dp))
            Text(
                "Tap a row in the widget to open its timeline. Its commits sit side by side, one slot for each:",
                color = c.muted,
                fontSize = 14.sp,
            )
            Spacer(Modifier.size(12.dp))
            for (l in Level.entries) {
                val words = if (l == Level.EACH) "commit" else l.label
                Row(
                    Modifier.fillMaxWidth().clickable {
                        level = l
                        scope.launch {
                            runCatching {
                                val glance = manager.getGlanceIdBy(id)
                                updateAppWidgetState(this@WidgetSettingsActivity, glance) { p ->
                                    p[LEVEL] = l.name
                                    p[PAGE] = 0
                                }
                                GitstatWidget().update(this@WidgetSettingsActivity, glance)
                            }
                            finish()
                        }
                    }.padding(vertical = 12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Box(
                        Modifier.size(18.dp).clip(CircleShape).background(if (l == level) c.green else c.border),
                        contentAlignment = Alignment.Center,
                    ) {
                        Box(Modifier.size(8.dp).clip(CircleShape).background(if (l == level) c.surface else c.border)) {}
                    }
                    Spacer(Modifier.width(14.dp))
                    Text(words.replaceFirstChar { it.uppercase() }, color = c.text, fontSize = 16.sp)
                }
            }
        }
    }
}
