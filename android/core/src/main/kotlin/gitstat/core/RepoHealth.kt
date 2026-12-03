package gitstat.core

import java.time.Instant

/*
 * What a repo's header opens, as the PC's health view does (src/timeline/health.rs): its open
 * pull requests, its branches by fate, how busy it has been, and how its default branch stands.
 * The phone reads GitHub only, so where the PC tells a checkout against its remote, this tells
 * the default branch's checks and pushes and the branches behind it.
 */

/** Days the activity chart covers, as on the PC. */
const val HEALTH_DAYS = 30

/** Branch names listed under a fate before "and N more", as on the PC. */
const val HEALTH_NAMES = 5

/** A branch's fate: done with, waiting on its pull request, or hanging with nothing to show for it. */
enum class Fate(val words: String) {
    MERGED("merged"),
    IN_REVIEW("in review"),
    HANGING("not merged"),
}

/** An open pull request as the health view lists it, with its branch's commits not on the default branch. */
data class HealthPr(val pr: Pr, val ahead: Int?)

data class RepoHealth(
    val prs: List<HealthPr>,
    /** Every branch but the default one, by fate, newest first within each. */
    val fates: Map<Fate, List<Branch>>,
    /** Commits on each of the last [HEALTH_DAYS] days, oldest first, today last. */
    val days: IntArray,
    /** When the newest commit read was made, Unix seconds; 0 with none. */
    val newest: Long,
    /** The oldest commit read is within the chart: older days may be missing. */
    val partial: Boolean,
    /** Branches the default branch has moved past, that would need updating. */
    val behind: List<Branch>,
) {
    val total: Int get() = days.sum()
    val active: Int get() = days.count { it > 0 }

    /** The chart's caption, as the PC's: "12 commits in 30 days, on 5 days". */
    fun activityWords(): String =
        "$total commit${if (total == 1) "" else "s"} in $HEALTH_DAYS days, on $active day${if (active == 1) "" else "s"}" +
            if (partial) " (of the commits read)" else ""

    companion object {
        fun of(repo: Repo, now: Long): RepoHealth {
            val fates = repo.branches.groupBy {
                when {
                    !it.hanging -> Fate.MERGED
                    it.pr != null -> Fate.IN_REVIEW
                    else -> Fate.HANGING
                }
            }.mapValues { (_, list) -> list.sortedByDescending { it.committedAt } }
            val days = IntArray(HEALTH_DAYS)
            for (c in repo.commits) {
                val age = (now - c.time).coerceAtLeast(0) / 86_400
                if (age < HEALTH_DAYS) days[HEALTH_DAYS - 1 - age.toInt()]++
            }
            val oldest = repo.commits.minOfOrNull { it.time }
            val prs = repo.openPrs.map { pr -> HealthPr(pr, repo.branches.firstOrNull { it.name == pr.headBranch }?.notInMain) }
            return RepoHealth(
                prs = prs.sortedByDescending { it.pr.number },
                fates = fates,
                days = days,
                newest = repo.commits.maxOfOrNull { it.time } ?: 0,
                partial = oldest != null && now - oldest < HEALTH_DAYS * 86_400L,
                behind = repo.branches.filter { it.hanging && it.mainAhead > 0 },
            )
        }

        /** [iso] as Unix seconds, or null when it isn't a time. */
        fun seconds(iso: String): Long? = runCatching { Instant.parse(iso).epochSecond }.getOrNull()
    }
}
