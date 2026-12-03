package gitstat.phone

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import gitstat.core.Repo
import gitstat.core.Snapshot

/**
 * A repo's menu, what holding its name opens, as the PC's right-click menu: open it on
 * GitHub, copy its default branch's name or its address, or hide it from every view.
 */
@Composable
fun RepoMenu(repo: Repo, local: gitstat.core.LocalStatus?, onClone: () -> Unit, onHide: () -> Unit, onClose: () -> Unit) {
    val c = LocalColors.current
    val uri = LocalUriHandler.current
    val clip = LocalClipboardManager.current
    Column(Modifier.fillMaxWidth().padding(bottom = 16.dp)) {
        Row(Modifier.padding(horizontal = 20.dp, vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            RepoMark(repo, 22.dp)
            Spacer(Modifier.width(10.dp))
            Text(repo.slug, color = c.text, fontSize = 17.sp, fontWeight = FontWeight.SemiBold)
        }
        if (local != null) {
            Text(
                "On the phone at ${local.name}: ${local.line()}",
                color = toneColor(local.tone),
                fontSize = 13.sp,
                modifier = Modifier.padding(horizontal = 20.dp, vertical = 4.dp),
            )
        }
        MenuLine("Open on GitHub") { uri.openUri(repo.url); onClose() }
        if (local == null) MenuLine("Clone to the phone") { onClone(); onClose() }
        MenuLine("Copy branch name (${repo.defaultBranch})") { clip.setText(AnnotatedString(repo.defaultBranch)); onClose() }
        MenuLine("Copy address") { clip.setText(AnnotatedString(repo.url)); onClose() }
        MenuLine("Hide this repo") { onHide(); onClose() }
    }
}

@Composable
private fun MenuLine(words: String, onClick: () -> Unit) {
    val c = LocalColors.current
    Text(
        words,
        color = c.text,
        fontSize = 15.sp,
        modifier = Modifier.fillMaxWidth().clickable(onClick = onClick).padding(horizontal = 20.dp, vertical = 14.dp),
    )
}

/** The hidden repos, each with a tap to show it again. */
@Composable
fun HiddenDialog(hidden: Set<String>, onShow: (String) -> Unit, onClose: () -> Unit) {
    val c = LocalColors.current
    AlertDialog(
        onDismissRequest = onClose,
        confirmButton = { TextButton(onClick = onClose) { Text("Done") } },
        title = { Text("Hidden repos") },
        text = {
            Column {
                if (hidden.isEmpty()) Text("None. Hold a repo's name to hide it.", color = c.muted, fontSize = 14.sp)
                for (slug in hidden.sorted()) {
                    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                        Text(slug, color = c.text, fontSize = 14.sp, modifier = Modifier.weight(1f))
                        TextButton(onClick = { onShow(slug) }) { Text("Show") }
                    }
                }
            }
        },
    )
}

/** The filter box, as typing in the PC's panel: only repos whose name or a branch holds the words. */
@Composable
fun FilterField(text: String, onText: (String) -> Unit) {
    OutlinedTextField(
        value = text,
        onValueChange = onText,
        singleLine = true,
        placeholder = { Text("Filter repos and branches") },
        trailingIcon = if (text.isEmpty()) null else ({ TextButton(onClick = { onText("") }) { Text("✕") } }),
        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
        modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 4.dp),
    )
}

/** [snap] without the [hidden] repos, and with only those matching [filter] (name or branch, any case). */
fun Snapshot.shown(hidden: Set<String>, filter: String): Snapshot {
    val f = filter.trim()
    if (hidden.isEmpty() && f.isEmpty()) return this
    return copy(
        repos = repos.filter { r ->
            r.slug !in hidden && (
                f.isEmpty() || r.slug.contains(f, ignoreCase = true) ||
                    r.defaultBranch.contains(f, ignoreCase = true) ||
                    r.branches.any { it.name.contains(f, ignoreCase = true) }
                )
        },
    )
}
