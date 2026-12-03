package gitstat.phone

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import gitstat.core.tree

/** A commit tapped in the widget's repo view, on its own, as the stack view's dived-into commit. */
class CommitActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        Hub.load(this)
        val slug = intent.getStringExtra(SLUG)
        val id = intent.getStringExtra(COMMIT)
        val repo = Store(this).snapshot()?.repos?.firstOrNull { it.slug == slug }
        val row = repo?.commits?.indexOfFirst { it.id == id } ?: -1
        if (repo == null || row < 0) {
            finish()
            return
        }
        val tree = repo.tree()
        setContent {
            GitstatTheme {
                val dark = isSystemInDarkTheme()
                val inks = remember(dark) { TreeInks(dark) }
                Box(Modifier.fillMaxSize().safeDrawingPadding()) {
                    FocusView(repo, tree, inks, row, 1f) { finish() }
                }
            }
        }
    }

    companion object {
        const val SLUG = "slug"
        const val COMMIT = "commit"
    }
}
