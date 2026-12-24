package gitstat.core

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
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
    /** Every branch but the default one, by fate: hanging ones oldest first, the rest newest first. */
    val fates: Map<Fate, List<Branch>>,
    /** Commits on each of the last [HEALTH_DAYS] days, oldest first, today last. */
    val days: IntArray,
    /** When the newest commit read was made, Unix seconds; 0 with none. */
    val newest: Long,
    /** The oldest commit read is within the chart: older days may be missing. */
    val partial: Boolean,
    /** Branches the default branch has moved past, that would need updating. */
    val behind: List<Branch>,
    /** Branches not read or compared, so in none of the [fates]. */
    val unread: Int = 0,
    /** The chart's caption, the PC's own: "12 commits in 30 days, on 5 days". */
    val words: String = "",
) {
    val total: Int get() = days.sum()
    val active: Int get() = days.count { it > 0 }

    fun activityWords(): String = words

    /** The branches in none of the fates: "3 branches not read"; null with none. */
    fun unreadWords(): String? = when (unread) {
        0 -> null
        1 -> "1 branch not read"
        else -> "$unread branches not read"
    }

    companion object {
        /**
         * [repo]'s health as the PC's health view works it out (`core/src/health.rs`): its
         * branches by fate (hanging ones oldest first, the likeliest forgotten) and its activity.
         */
        fun of(repo: Repo, now: Long): RepoHealth {
            val input = buildJsonObject {
                put("now", now)
                // Older commits may be missing from the newest one whose parents weren't read.
                put("stops_at", GitHub.stopsAt(repo.commits))
                put("times", JsonArray(repo.commits.map { JsonPrimitive(it.time) }))
                put("branches", JsonArray(repo.branches.filter { it.known }.map { b ->
                    buildJsonObject {
                        put("name", b.name)
                        put("merged", !b.hanging)
                        put("time", seconds(b.committedAt) ?: 0)
                        put("pr", b.pr?.let { if (it.draft) "draft" else "open" })
                    }
                }))
            }
            val out = Json.parseToJsonElement(Native.health(input.toString())).jsonObject
            val byName = repo.branches.associateBy { it.name }
            fun list(key: String) = out[key]!!.jsonArray.mapNotNull { byName[it.jsonPrimitive.content] }
            val fates = mapOf(Fate.MERGED to list("merged"), Fate.IN_REVIEW to list("in_review"), Fate.HANGING to list("hanging"))
                .filterValues { it.isNotEmpty() }
            val prs = repo.openPrs.map { pr -> HealthPr(pr, byName[pr.headBranch]?.takeIf { !pr.fork && it.compared }?.notInMain) }
            return RepoHealth(
                prs = prs.sortedByDescending { it.pr.number },
                fates = fates,
                days = out["days"]!!.jsonArray.map { it.jsonPrimitive.int }.toIntArray(),
                newest = repo.commits.maxOfOrNull { it.time } ?: 0,
                partial = out["partial"]!!.jsonPrimitive.boolean,
                behind = repo.branches.filter { it.hanging && it.mainAhead > 0 },
                unread = repo.unread,
                words = out["words"]!!.jsonPrimitive.content,
            )
        }

        /** [iso] as Unix seconds, or null when it isn't a time. */
        fun seconds(iso: String): Long? = runCatching { Instant.parse(iso).epochSecond }.getOrNull()
    }
}
