package gitstat.phone

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import gitstat.core.Checks
import gitstat.core.Fate
import gitstat.core.HEALTH_DAYS
import gitstat.core.HEALTH_NAMES
import gitstat.core.Repo
import gitstat.core.RepoHealth

/**
 * What a repo's header opens in the vertical view, in place of its tree, as the PC's header
 * opens its health view: its open pull requests, its branches by fate, how busy it has been,
 * and how its default branch stands. A tap on the header again, or back, returns to the tree.
 */
@Composable
fun HealthView(repo: Repo, modifier: Modifier = Modifier) {
    val c = LocalColors.current
    val uri = LocalUriHandler.current
    val now = System.currentTimeMillis() / 1000
    val h = remember(repo) { RepoHealth.of(repo, now) }
    Column(modifier.padding(horizontal = 14.dp, vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
        Section("Pull requests") {
            if (h.prs.isEmpty()) Text("No open pull requests", color = c.muted, fontSize = 13.sp)
            for (p in h.prs) {
                val shape = RoundedCornerShape(8.dp)
                Column(
                    Modifier.fillMaxWidth().clip(shape).border(1.dp, c.border, shape).background(c.bg)
                        .clickable { uri.openUri(p.pr.url) }.padding(10.dp),
                    verticalArrangement = Arrangement.spacedBy(5.dp),
                ) {
                    Text("#${p.pr.number} ${p.pr.title}", color = c.text, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalAlignment = Alignment.CenterVertically) {
                        Chip(if (p.pr.draft) "Draft" else "Open", if (p.pr.draft) c.muted else c.green)
                        p.ahead?.let { Chip("+$it commit" + if (it == 1) "" else "s", c.amber) }
                        Text(p.pr.headBranch, color = c.muted, fontSize = 12.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                }
            }
        }
        Section("Branches") {
            val tones = mapOf(Fate.MERGED to c.purple, Fate.IN_REVIEW to c.green, Fate.HANGING to c.red)
            val total = h.fates.values.sumOf { it.size }
            if (total == 0) {
                Text("Only ${repo.defaultBranch}", color = c.muted, fontSize = 13.sp)
            } else {
                // The fates side by side in one bar, as on the PC.
                Canvas(Modifier.fillMaxWidth().height(8.dp).clip(RoundedCornerShape(4.dp))) {
                    var x = 0f
                    for (f in Fate.entries) {
                        val n = h.fates[f]?.size ?: 0
                        if (n == 0) continue
                        val w = size.width * n / total
                        drawRect(tones.getValue(f), Offset(x, 0f), Size(w, size.height))
                        x += w
                    }
                }
                for (f in Fate.entries) {
                    val list = h.fates[f].orEmpty()
                    if (list.isEmpty()) continue
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Box(Modifier.size(8.dp).background(tones.getValue(f), CircleShape))
                        Spacer(Modifier.width(8.dp))
                        Text("${list.size} ${f.words}", color = c.text, fontSize = 13.sp)
                    }
                    // Merged ones are done with: their names matter least.
                    val shown = if (f == Fate.MERGED) 0 else HEALTH_NAMES
                    for (b in list.take(shown)) {
                        val parts = listOfNotNull(
                            b.name,
                            ago(b.committedAt).takeIf { it.isNotEmpty() },
                            "+${b.notInMain}",
                            b.pr?.let { "PR #${it.number}" },
                        )
                        Text(
                            parts.joinToString(" · "),
                            color = c.muted,
                            fontSize = 12.sp,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.padding(start = 16.dp).clickable { uri.openUri(b.url) },
                        )
                    }
                    if (shown > 0 && list.size > shown) {
                        Text("and ${list.size - shown} more", color = c.muted, fontSize = 12.sp, modifier = Modifier.padding(start = 16.dp))
                    }
                }
            }
            if (repo.branchCount > repo.branches.size + 1) {
                Text("${repo.branchCount} branches on GitHub, the newest ${repo.branches.size + 1} read", color = c.muted, fontSize = 12.sp)
            }
        }
        Section("Activity") {
            val most = (h.days.maxOrNull() ?: 0).coerceAtLeast(1)
            val bar = c.green
            Canvas(Modifier.fillMaxWidth().height(44.dp)) {
                val gap = 2.dp.toPx()
                val w = (size.width - gap * (HEALTH_DAYS - 1)) / HEALTH_DAYS
                for ((i, n) in h.days.withIndex()) {
                    val bh = if (n == 0) 2.dp.toPx() else maxOf(size.height * n / most, 4.dp.toPx())
                    drawRoundRect(
                        if (n == 0) c.border else bar,
                        Offset(i * (w + gap), size.height - bh),
                        Size(w, bh),
                        CornerRadius(2.dp.toPx()),
                    )
                }
            }
            Row(Modifier.fillMaxWidth()) {
                Text("${HEALTH_DAYS}d ago", color = c.muted, fontSize = 11.sp, modifier = Modifier.weight(1f))
                Text("today", color = c.muted, fontSize = 11.sp)
            }
            Text(h.activityWords(), color = c.muted, fontSize = 12.sp)
            if (h.newest > 0) Text("Newest commit on any branch ${ago(h.newest * 1000)}", color = c.muted, fontSize = 12.sp)
        }
        Section(repo.defaultBranch) {
            val (checks, tone) = when (repo.checksState) {
                Checks.PASSING -> "Checks passing" to c.green
                Checks.FAILING -> "Checks failing" to c.red
                Checks.PENDING -> "Checks running" to c.amber
                Checks.NONE -> "No checks" to c.muted
            }
            Text(checks, color = tone, fontSize = 13.sp)
            ago(repo.pushedAt).takeIf { it.isNotEmpty() }?.let { Text("Pushed $it", color = c.muted, fontSize = 12.sp) }
            if (h.behind.isNotEmpty()) {
                Text(
                    "${branchCount(h.behind.size)} behind ${repo.defaultBranch}: " + h.behind.joinToString(", ") { "${it.name} (${it.mainAhead})" },
                    color = c.amber,
                    fontSize = 12.sp,
                )
            }
            repo.problem?.let { Text(it, color = c.amber, fontSize = 12.sp) }
            Text(
                "Open on GitHub ↗",
                color = Color(0xFF3D7BE0),
                fontSize = 13.sp,
                modifier = Modifier.clickable { uri.openUri(repo.url) }.padding(vertical = 4.dp),
            )
        }
    }
}

/** A heading and what it heads, as on the PC. */
@Composable
private fun Section(title: String, body: @Composable () -> Unit) {
    val c = LocalColors.current
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(title.uppercase(), color = c.muted, fontSize = 12.sp, fontWeight = FontWeight.SemiBold)
        body()
    }
}

@Composable
private fun Chip(text: String, color: Color) {
    Text(
        text,
        color = color,
        fontSize = 11.sp,
        modifier = Modifier.border(1.dp, color.copy(alpha = 0.6f), RoundedCornerShape(50)).padding(horizontal = 7.dp, vertical = 1.dp),
    )
}
