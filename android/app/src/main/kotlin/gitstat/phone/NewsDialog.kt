package gitstat.phone

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Checkbox
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import gitstat.core.NewsKind

/**
 * The notification switches, as the PC's Settings > Icon and badge > Notifications: one for
 * all of them, and one per kind of news.
 */
@Composable
fun NewsDialog(on: Boolean, kinds: Set<String>, onAll: (Boolean) -> Unit, onKinds: (Set<String>) -> Unit, onClose: () -> Unit) {
    val c = LocalColors.current
    AlertDialog(
        onDismissRequest = onClose,
        confirmButton = { TextButton(onClick = onClose) { Text("Done") } },
        title = { Text("Notifications") },
        text = {
            Column {
                Row(
                    Modifier.fillMaxWidth().clickable { onAll(!on) }.padding(vertical = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text("Notify me", color = c.text, fontSize = 15.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f))
                    Switch(checked = on, onCheckedChange = onAll)
                }
                for (k in NewsKind.entries) {
                    val checked = k.name in kinds
                    val flip = { onKinds(if (checked) kinds - k.name else kinds + k.name) }
                    Row(
                        Modifier.fillMaxWidth().clickable(enabled = on, onClick = flip),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Checkbox(checked = checked, onCheckedChange = { flip() }, enabled = on)
                        Spacer(Modifier.width(4.dp))
                        Text(k.words, color = if (on) c.text else c.muted, fontSize = 14.sp)
                    }
                }
            }
        },
    )
}
