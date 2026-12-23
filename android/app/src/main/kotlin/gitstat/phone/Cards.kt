package gitstat.phone

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import gitstat.core.CommitDetail
import gitstat.core.Repo
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter

/** Commits' whole messages and sizes, read from GitHub once each, for their cards. */
object Details {
    private val read = mutableStateMapOf<String, Result<CommitDetail>>()
    /** Held while a commit is read: another card of it waits, and reads it should the first be cancelled. */
    private val reading = mutableMapOf<String, Mutex>()

    /** [id]'s detail once read: null while it is being read. */
    @Composable
    fun of(repo: Repo, id: String): Result<CommitDetail>? {
        val context = LocalContext.current
        LaunchedEffect(id) {
            val had = read[id]
            if (had?.isSuccess == true) return@LaunchedEffect
            reading.getOrPut(id) { Mutex() }.withLock {
                if (read[id] === had) read[id] = Hub.commit(context, repo, id)
            }
        }
        return read[id]
    }
}

private val LOCAL = DateTimeFormatter.ofPattern("EEE d MMM yyyy, HH:mm").withZone(ZoneId.systemDefault())

/** How much of a commit a [CommitBody] says, and how big. */
enum class BodyLook {
    /** The whole card, its subject first. */
    WHOLE,

    /** The whole card, small: for the chronology's narrow cards. */
    SMALL,

    /** All but its message, which shows above the card already. */
    DETAILS,
}

/**
 * What a commit's card says, as the PC's open cells and chronology cards do: its message first
 * (as [look] says), then its short id in its dot's colour, who and when, its size, and its
 * branches and what its colour says, then copy and open buttons.
 */
@Composable
fun CommitBody(p: Picked, look: BodyLook, modifier: Modifier = Modifier) {
    val small = when (look) {
        BodyLook.SMALL -> true
        BodyLook.WHOLE, BodyLook.DETAILS -> false
    }
    val c = LocalColors.current
    val context = LocalContext.current
    val uri = LocalUriHandler.current
    val detail = Details.of(p.repo, p.commit.id)
    val d = detail?.getOrNull()
    val size: TextUnit = if (small) 12.sp else 13.sp
    Column(modifier, verticalArrangement = Arrangement.spacedBy(if (small) 3.dp else 5.dp)) {
        if (look != BodyLook.DETAILS) {
            Text(p.commit.subject, color = c.text, fontWeight = FontWeight.SemiBold, fontSize = size)
            val body = d?.message?.substringAfter('\n', "")?.trim().orEmpty().ifEmpty { p.commit.body }
            if (body.isNotEmpty()) Text(body, color = c.text, fontSize = size)
        }
        Row {
            Text(p.commit.id.take(7), color = Color(p.color), fontFamily = FontFamily.Monospace, fontSize = size)
            Spacer(Modifier.width(8.dp))
            Text(
                p.commit.author.ifEmpty { "someone" } + " · " + ago(p.commit.time * 1000),
                color = c.muted,
                fontSize = size,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        Text(LOCAL.format(Instant.ofEpochSecond(p.commit.time)), color = c.muted, fontSize = size)
        Text(
            when {
                d?.additions != null && d.deletions != null ->
                    "+${d.additions} −${d.deletions}" + (d.files?.let { " in $it file" + if (it == 1) "" else "s" } ?: "")
                detail?.isFailure == true -> "Couldn't read its size"
                else -> "…"
            },
            color = c.muted,
            fontSize = size,
        )
        val parts = p.refs + listOfNotNull(p.what.ifEmpty { null })
        if (parts.isNotEmpty()) Text(parts.joinToString(" · "), color = c.muted, fontSize = size)
        Row(horizontalArrangement = Arrangement.spacedBy(16.dp)) {
            Link("Copy id", size) { copy(context, p.commit.id) }
            Link("Open on GitHub ↗", size) { uri.openUri("${p.repo.url}/commit/${p.commit.id}") }
        }
    }
}

@Composable
private fun Link(text: String, size: TextUnit, onClick: () -> Unit) {
    Text(
        text,
        color = Color(0xFF3D7BE0),
        fontSize = size,
        modifier = Modifier.clickable(onClick = onClick).padding(vertical = 4.dp),
    )
}

private fun copy(context: Context, text: String) {
    val cm = context.getSystemService(ClipboardManager::class.java) ?: return
    cm.setPrimaryClip(ClipData.newPlainText("commit", text))
}
