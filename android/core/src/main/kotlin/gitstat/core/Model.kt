package gitstat.core

import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json

/** What a repo's dot shows: the whole point of the phone view. */
enum class Health {
    /** Some branch has commits that aren't on the default branch yet: a hanging branch. */
    RED,

    /** Every branch is merged: the default branch has everything. */
    GREEN,

    /** Not read, or not all of it, and what was read is merged: nothing says it's fine. */
    UNKNOWN,
}

/** The default branch's combined checks, as gitstat's tray shows them. */
enum class Checks { PASSING, FAILING, PENDING, NONE }

/** A pull request's review state, as the PC's panel shows it. */
enum class Review { APPROVED, CHANGES_REQUESTED, REQUIRED, NONE }

@Serializable
data class Pr(
    val number: Int,
    val title: String,
    val url: String,
    val draft: Boolean,
    val headBranch: String,
    val author: String = "",
    /** When it last changed (ISO 8601), or "". */
    val updatedAt: String = "",
    /** Its review decision, by name (see [Review]). */
    val review: String = Review.NONE.name,
    /** Who is asked to review it, by login. */
    val reviewers: List<String> = emptyList(),
    /** Its head commit's checks, by name (see [Checks]). */
    val checks: String = Checks.NONE.name,
    /** It can't merge cleanly. */
    val conflicts: Boolean = false,
    /** Its head commit, so failing checks on the same commit aren't told twice. */
    val head: String = "",
    /** It comes from a fork: [headBranch] is the fork's branch, not one of this repo's. */
    val fork: Boolean = false,
) {
    val reviewState: Review get() = runCatching { Review.valueOf(review) }.getOrDefault(Review.NONE)
    val checksState: Checks get() = runCatching { Checks.valueOf(checks) }.getOrDefault(Checks.NONE)

    /** Its branch as shown, a fork's said to be one. */
    val from: String get() = if (fork) "$headBranch (fork)" else headBranch

    /** Whether [login] is asked to review it. */
    fun asks(login: String): Boolean = login.isNotEmpty() && login in reviewers

    /** Something on it needs a look, as on the PC: failing checks, conflicts or changes requested. */
    val needsAttention: Boolean
        get() = checksState == Checks.FAILING || conflicts || reviewState == Review.CHANGES_REQUESTED
}

@Serializable
data class Branch(
    val name: String,
    val url: String,
    /** Commits on this branch that the default branch doesn't have. */
    val notInMain: Int,
    /** Commits on the default branch that this branch doesn't have. */
    val mainAhead: Int,
    /** When its tip was committed (ISO 8601), or "" when GitHub didn't say. */
    val committedAt: String = "",
    /** Its open pull request, if it has one. */
    val pr: Pr? = null,
    /** Its tip is the head of a merged pull request (a squash or rebase merge). */
    val mergedByPr: Boolean = false,
    /** Its tip commit's id. */
    val tip: String = "",
    /** GitHub compared it with the default branch; when not, [notInMain] says nothing. */
    val compared: Boolean = true,
) {
    /** It is known whether the default branch has its work. */
    val known: Boolean get() = compared || mergedByPr

    /** A branch counts as hanging while it holds work the default branch doesn't have. */
    val hanging: Boolean get() = notInMain > 0 && !mergedByPr
}

@Serializable
data class Repo(
    /** `owner/name`. */
    val slug: String,
    val url: String,
    val private: Boolean,
    val fork: Boolean,
    val pushedAt: String,
    val defaultBranch: String,
    /** The default branch's checks, by name (see [Checks]). */
    val checks: String = Checks.NONE.name,
    /** Every branch but the default one, newest first. */
    val branches: List<Branch> = emptyList(),
    /** How many branches GitHub has, the default one included; more than were read when large. */
    val branchCount: Int = 0,
    val openPrs: List<Pr> = emptyList(),
    /** Set when this repo's details couldn't be read. */
    val problem: String? = null,
    /** The default branch's tip commit's id. */
    val defaultTip: String = "",
    /** Recent commits of every branch read, newest first with children before parents. */
    val commits: List<Commit> = emptyList(),
    /** The repo's own icon, `.gitstat/icon.svg` on the default branch, as on the PC. */
    val icon: String? = null,
) {
    val name: String get() = slug.substringAfter('/')
    val owner: String get() = slug.substringBefore('/')
    val hanging: List<Branch> get() = branches.filter { it.hanging }
    val checksState: Checks get() = runCatching { Checks.valueOf(checks) }.getOrDefault(Checks.NONE)

    /** How many branches weren't read or compared, so may be merged or not. */
    val unread: Int
        get() = (branchCount - 1 - branches.size).coerceAtLeast(0) + branches.count { !it.known }

    /** Its details were read at least once, so with a [problem] it still shows the last ones. */
    val wasRead: Boolean get() = defaultTip.isNotEmpty()

    /** The open pull request of its own branch [name], if that has one. */
    fun prOf(name: String): Pr? = openPrs.firstOrNull { !it.fork && it.headBranch == name }

    /** How it stands in a few words, matching [health]. */
    val standing: String
        get() = when {
            problem != null -> "couldn't read"
            hanging.isNotEmpty() -> "${hanging.size} not merged"
            unread > 0 -> "$unread not read"
            else -> "all merged"
        }

    val health: Health
        get() = when {
            problem != null -> Health.UNKNOWN
            hanging.isNotEmpty() -> Health.RED
            unread > 0 -> Health.UNKNOWN
            else -> Health.GREEN
        }
}

/** One full read of the account's repos: what the app, the widget and the cache hold. */
@Serializable
data class Snapshot(
    val login: String,
    /** When it was read, in milliseconds since 1970. */
    val readAt: Long,
    val repos: List<Repo>,
    /** The account's display name, as commits carry it: its own pushes aren't news. */
    val name: String = "",
) {
    /** Red repos first, then the rest; most recently pushed first within each. */
    fun sorted(): List<Repo> = repos.sortedWith(
        compareBy<Repo> { it.health.ordinal }.thenByDescending { it.pushedAt },
    )

    val redCount: Int get() = repos.count { it.health == Health.RED }

    /** Repos that couldn't be read, or not wholly, so may have branches not merged. */
    val unknownCount: Int get() = repos.count { it.health == Health.UNKNOWN }

    /** What the repos' dots add up to: red with any red, green only when every repo is. */
    val health: Health
        get() = when {
            redCount > 0 -> Health.RED
            unknownCount > 0 -> Health.UNKNOWN
            else -> Health.GREEN
        }

    /**
     * Every open pull request, most pressing first, as the PC's panel lists them: those asking
     * [login]'s review, then those needing attention, drafts last, newest activity first within each.
     */
    fun prsInOrder(): List<Pair<Repo, Pr>> =
        repos.flatMap { r -> r.openPrs.map { r to it } }.sortedWith(
            compareBy<Pair<Repo, Pr>>({ !it.second.asks(login) }, { !it.second.needsAttention }, { it.second.draft })
                .thenByDescending { it.second.updatedAt },
        )

    /** The repos that are red now but weren't in [before] (a repo new since then counts when it starts red;
     * the very first read, with nothing [before], reports none). */
    fun newlyRed(before: Snapshot?): List<Repo> {
        if (before == null) return emptyList()
        val was = before.repos.associateBy { it.slug }
        return repos.filter { it.health == Health.RED && was[it.slug]?.health != Health.RED }
    }

    fun toJson(): String = JSON.encodeToString(serializer(), this)

    companion object {
        private val JSON = Json { ignoreUnknownKeys = true }

        /** The cached snapshot, or null when it's missing or from an older app that can't be read. */
        fun fromJson(text: String): Snapshot? = try {
            JSON.decodeFromString(serializer(), text)
        } catch (e: Exception) {
            null
        }
    }
}
