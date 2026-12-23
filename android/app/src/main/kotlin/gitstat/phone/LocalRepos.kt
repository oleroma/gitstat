package gitstat.phone

import android.content.Intent
import android.os.Build
import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.activity.compose.LocalActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.net.toUri
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import gitstat.core.LocalStatus
import gitstat.core.Tone
import kotlinx.coroutines.launch

/** A local state's colour, as the PC's: green synced, amber only local work, red needs you. */
@Composable
fun toneColor(tone: Tone): Color {
    val c = LocalColors.current
    return when (tone) {
        Tone.GREEN -> c.green
        Tone.AMBER -> c.amber
        Tone.RED -> c.red
    }
}

/** A clone's state as one line: its branch, then the PC's status text, in its colour. */
fun LocalStatus.line(): String = listOfNotNull(branch?.takeIf { offTrunk }, label).joinToString(" · ")

/** Runs [then] each time the screen is back in front. */
@Composable
private fun OnResume(then: () -> Unit) {
    val activity = LocalActivity.current as? ComponentActivity ?: return
    val current by rememberUpdatedState(then)
    DisposableEffect(activity) {
        val observer = LifecycleEventObserver { _, event -> if (event == Lifecycle.Event.ON_RESUME) current() }
        activity.lifecycle.addObserver(observer)
        onDispose { activity.lifecycle.removeObserver(observer) }
    }
}

/**
 * Asks for the file access shared storage needs: on its settings page from Android 11 on,
 * where it's All files access, and before it with Android's own question, or on the app's
 * settings page once Android no longer asks. [onAnswer] runs after that question.
 */
@Composable
private fun AllowFiles(onAnswer: () -> Unit) {
    val context = LocalContext.current
    fun openPage(page: String) = context.startActivity(Intent(page, "package:${context.packageName}".toUri()))
    val ask = rememberLauncherForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) { given ->
        val asksAgain = Hub.STORAGE.any { (context as? ComponentActivity)?.shouldShowRequestPermissionRationale(it) == true }
        if (given.values.any { !it } && !asksAgain) openPage(Settings.ACTION_APPLICATION_DETAILS_SETTINGS)
        onAnswer()
    }
    TextButton(
        onClick = {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                openPage(Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION)
            } else {
                ask.launch(Hub.STORAGE)
            }
        },
    ) { Text("Allow file access") }
}

/**
 * The repos on the phone: the folder watched (as the PC's `path`), the file access it needs,
 * and each repo found with its state. Repos are cloned there from a repo's menu.
 */
@Composable
fun LocalReposDialog(state: UiState, onClose: () -> Unit) {
    val c = LocalColors.current
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var folder by remember { mutableStateOf(state.localRoot) }
    var reading by remember { mutableStateOf(false) }
    var allowed by remember { mutableStateOf(Hub.canReadFiles(context)) }
    // Allowed on a settings page: known as soon as it's back from there.
    OnResume { allowed = Hub.canReadFiles(context) }
    AlertDialog(
        onDismissRequest = onClose,
        confirmButton = {
            TextButton(
                enabled = allowed && !reading,
                onClick = {
                    Hub.setLocalRoot(context, folder)
                    reading = true
                    scope.launch { Hub.loadLocal(context); reading = false }
                },
            ) { Text(if (reading) "Reading…" else "Read now") }
        },
        dismissButton = { TextButton(onClick = onClose) { Text("Done") } },
        title = { Text("Local repos") },
        text = {
            Column(Modifier.heightIn(max = 480.dp).verticalScroll(rememberScrollState())) {
                Text(
                    "gitstat reads every git repo in this folder, as the PC reads its own, and shows " +
                        "their state beside the GitHub ones. Clone a repo here from its menu (hold its name).",
                    color = c.muted,
                    fontSize = 13.sp,
                )
                Spacer(Modifier.height(10.dp))
                OutlinedTextField(
                    value = folder,
                    onValueChange = { folder = it },
                    singleLine = true,
                    label = { Text("Folder") },
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
                    modifier = Modifier.fillMaxWidth(),
                )
                if (!allowed) {
                    Spacer(Modifier.height(8.dp))
                    Text("gitstat needs file access to read repos in shared storage.", color = c.amber, fontSize = 13.sp)
                    AllowFiles { allowed = Hub.canReadFiles(context) }
                }
                Spacer(Modifier.height(10.dp))
                if (state.local.isEmpty()) {
                    Text(if (allowed) "No repos found there yet." else "", color = c.muted, fontSize = 13.sp)
                }
                for (l in state.local.sortedBy { it.name.lowercase() }) {
                    Column(Modifier.fillMaxWidth().padding(vertical = 6.dp)) {
                        Row {
                            Text(l.name, color = c.text, fontSize = 15.sp, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                            Text(l.slug ?: "not on GitHub", color = c.muted, fontSize = 12.sp, maxLines = 1)
                        }
                        Text(l.line(), color = toneColor(l.tone), fontSize = 13.sp, maxLines = 2, overflow = TextOverflow.Ellipsis)
                    }
                }
            }
        },
    )
}
