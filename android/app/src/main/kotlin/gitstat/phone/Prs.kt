package gitstat.phone

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import gitstat.core.Checks
import gitstat.core.Pr
import gitstat.core.Repo
import gitstat.core.Review

/** The heading over the open pull requests, as at the bottom of the PC's panel. */
@Composable
fun PrsHeading(count: Int) {
    val c = LocalColors.current
    Text(
        "PULL REQUESTS · $count",
        color = c.muted,
        fontSize = 12.sp,
        fontWeight = FontWeight.SemiBold,
        modifier = Modifier.padding(start = 14.dp, end = 14.dp, top = 18.dp, bottom = 6.dp),
    )
}

/**
 * An open pull request as the PC's panel lists it: the repo's icon, its number and title, and
 * what stands in its way (a review asked of you, failing checks, conflicts, changes asked for,
 * approval). A tap opens it on GitHub.
 */
@Composable
fun PrRow(repo: Repo, pr: Pr, login: String) {
    val c = LocalColors.current
    val uri = LocalUriHandler.current
    Row(
        Modifier.fillMaxWidth().clickable { uri.openUri(pr.url) }.padding(horizontal = 14.dp, vertical = 8.dp),
        verticalAlignment = Alignment.Top,
    ) {
        RepoMark(repo, 18.dp)
        Spacer(Modifier.width(10.dp))
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(
                "#${pr.number} ${pr.title}",
                color = c.text,
                fontSize = 14.sp,
                fontWeight = if (pr.asks(login)) FontWeight.SemiBold else FontWeight.Normal,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
            val marks = buildList<Pair<String, Color>> {
                if (pr.asks(login)) add("review asked of you" to c.amber)
                when (pr.checksState) {
                    Checks.FAILING -> add("checks failing" to c.red)
                    Checks.PENDING -> add("checks running" to c.amber)
                    Checks.PASSING -> add("checks passing" to c.green)
                    Checks.NONE -> {}
                }
                if (pr.conflicts) add("conflicts" to c.red)
                when (pr.reviewState) {
                    Review.CHANGES_REQUESTED -> add("changes asked" to c.red)
                    Review.APPROVED -> add("approved" to c.green)
                    Review.REQUIRED, Review.NONE -> {}
                }
                if (pr.draft) add("draft" to c.muted)
            }
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                for ((words, tone) in marks) Text(words, color = tone, fontSize = 12.sp, maxLines = 1)
            }
            Text(
                listOfNotNull(repo.name, pr.headBranch, pr.author.takeIf { it.isNotEmpty() }).joinToString(" · "),
                color = c.muted,
                fontSize = 12.sp,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}
