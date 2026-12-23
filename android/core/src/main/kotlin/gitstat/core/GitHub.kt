package gitstat.core

import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.put
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL

/**
 * Reads the account's repos from GitHub's GraphQL API, strictly read-only like gitstat on the
 * PC: every request is a GraphQL `query`, never a mutation, sent as a POST to /graphql because
 * that is how GitHub's GraphQL API takes every request.
 *
 * One query lists the repos (100 a page, the same repos gitstat's GitHub list shows: the
 * account's own and its organisations', not archived), then one query per [BATCH] repos reads
 * every branch compared with the default branch, plus the open and merged pull requests.
 */
class GitHub(private val post: (query: String) -> String) {

    /**
     * Reads everything; throws [GitHubException] when GitHub can't be read at all. A batch that
     * fails is read again a repo at a time, as one heavy repo can fail it; a repo that still
     * can't be read keeps what [before] had of it, with why.
     */
    fun read(now: Long = System.currentTimeMillis(), before: Snapshot? = null): Snapshot {
        val (who, listed) = listRepos()
        val (login, name) = who
        val was = before?.repos?.associateBy { it.slug }.orEmpty()
        val repos = listed.chunked(BATCH).flatMap(::readBatch).map { repo ->
            val old = was[repo.slug]?.takeIf { repo.problem != null && it.wasRead }
            old?.copy(problem = repo.problem) ?: repo
        }
        return Snapshot(login, now, repos, name = name)
    }

    /** [batch] read, together or else one by one; a repo that can't be has its problem set. */
    private fun readBatch(batch: List<Repo>): List<Repo> = try {
        details(batch)
    } catch (e: GitHubException) {
        when {
            e.fatal -> throw e
            batch.size == 1 -> batch.map { it.copy(problem = e.message) }
            else -> batch.flatMap { readBatch(listOf(it)) }
        }
    }

    /** The account's login and display name, and its repos. */
    private fun listRepos(): Pair<Pair<String, String>, List<Repo>> {
        val repos = mutableListOf<Repo>()
        var login = ""
        var name = ""
        var after: String? = null
        for (page in 0 until MAX_REPO_PAGES) {
            val data = ask(reposQuery(after))
            val viewer = data.obj("viewer")
            login = viewer.str("login") ?: login
            name = viewer.str("name") ?: name
            val list = viewer.obj("repositories")
            for (n in list.arr("nodes")) {
                val o = n as? JsonObject ?: continue
                val slug = o.str("nameWithOwner") ?: continue
                val default = o.obj("defaultBranchRef").str("name") ?: continue // empty repo
                if (!SLUG.matches(slug)) continue
                repos += Repo(
                    slug = slug,
                    url = o.str("url") ?: "https://github.com/$slug",
                    private = o.bool("isPrivate"),
                    fork = o.bool("isFork"),
                    pushedAt = o.str("pushedAt") ?: "",
                    defaultBranch = default,
                )
            }
            val info = list.obj("pageInfo")
            if (!info.bool("hasNextPage")) break
            after = info.str("endCursor") ?: break
        }
        return (login to name) to repos
    }

    private fun details(batch: List<Repo>): List<Repo> {
        val reply = JSON.decodeFromString<Details>(Native.details(batchJson(batch, url = true), post(detailsQuery(batch))))
        reply.error?.let { throw GitHubException(it) }
        return batch.mapIndexed { i, repo ->
            val r = reply.repos.getOrNull(i) ?: return@mapIndexed repo.copy(problem = "GitHub returned nothing for this repo")
            if (r.problem != null) return@mapIndexed repo.copy(problem = r.problem)
            val rest = r.branchesAfter?.let { restOfBranches(repo, it) }.orEmpty()
            val read = repo.copy(
                pushedAt = r.pushedAt ?: repo.pushedAt,
                icon = r.icon,
                defaultTip = r.defaultTip,
                commits = r.commits,
                checks = r.checks,
                branches = r.branches,
                branchCount = r.branchCount,
                openPrs = r.openPrs,
                problem = null,
            )
            read.copy(branches = read.branches + rest.map { it.copy(pr = read.prOf(it.name)) })
        }
    }

    /**
     * [repo]'s branches from [after] on, a page at a time. One that can't be read ends them:
     * the repo then says how many it doesn't know ([Repo.unread]).
     */
    private fun restOfBranches(repo: Repo, after: String): List<Branch> {
        val branches = mutableListOf<Branch>()
        var next: String? = after
        for (page in 0 until MAX_BRANCH_PAGES) {
            val from = next ?: break
            val input = buildJsonObject {
                put("slug", repo.slug)
                put("url", repo.url)
                put("default", repo.defaultBranch)
                put("after", from)
            }.toString()
            val rest = try {
                JSON.decodeFromString<Rest>(Native.rest(input, post(Native.restQuery(input))))
            } catch (e: GitHubException) {
                if (e.fatal) throw e
                break
            }
            if (rest.error != null) break
            branches += rest.branches
            next = rest.after
        }
        return branches
    }

    /** Reads [repo] alone again, as a pull in its page asks; throws [GitHubException] when it can't. */
    fun readOne(repo: Repo): Repo = details(listOf(repo.copy(problem = null))).first()

    /**
     * Reads older history for [repo]'s tree, as scrolling to its end asks: from each commit whose
     * parent wasn't read yet (the default branch's oldest first), up to [MORE_ROOTS] of them, and
     * returns [repo] with those commits added. Throws [GitHubException].
     */
    fun more(repo: Repo): Repo {
        val roots = openEnds(repo.commits).take(MORE_ROOTS)
        if (roots.isEmpty()) return repo
        val input = buildJsonObject {
            put("slug", repo.slug)
            put("roots", JsonArray(roots.map { JsonPrimitive(it) }))
        }.toString()
        val reply = JSON.decodeFromString<More>(Native.more(post(Native.moreQuery(input)), roots.size))
        reply.error?.let { throw GitHubException(it) }
        val have = repo.commits.mapTo(HashSet()) { it.id }
        val added = reply.commits.filter { it.id !in have }
        return if (added.isEmpty()) repo else repo.copy(commits = Tree.order(repo.commits + added))
    }

    /** A commit's whole message and size, read when it's tapped. Throws [GitHubException]. */
    fun commit(repo: Repo, id: String): CommitDetail {
        val data = ask(commitQuery(repo, id))
        val c = data.obj("repository").obj("object")
        val message = c.str("message") ?: throw GitHubException("GitHub has no commit $id")
        return CommitDetail(
            message = message.trimEnd(),
            additions = c.int("additions"),
            deletions = c.int("deletions"),
            files = c.int("changedFilesIfAvailable"),
        )
    }

    /** Runs one query and returns its `data`; GraphQL errors with no data throw. */
    private fun ask(query: String): JsonObject {
        val text = post(query)
        val root = try {
            JSON.parseToJsonElement(text) as? JsonObject
        } catch (e: Exception) {
            null
        } ?: throw GitHubException("GitHub sent something that isn't JSON")
        val data = root["data"] as? JsonObject
        val errors = root.arr("errors").mapNotNull { (it as? JsonObject)?.str("message") }
        if (data == null) {
            throw GitHubException(errors.firstOrNull() ?: root.str("message") ?: "GitHub sent no data")
        }
        return data
    }

    companion object {
        /** Repos per details query; each repo reads up to 30 compared branches (see `core/src/phone_github.rs`). */
        const val BATCH = 5
        /** Open ends read from when scrolling asks for more. */
        const val MORE_ROOTS = 8
        const val MAX_REPO_PAGES = 10
        /** Pages of branches read past a repo's newest, each up to 50 (`REST_BRANCHES`). */
        const val MAX_BRANCH_PAGES = 10
        private val SLUG = Regex("^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$")
        private val JSON = Json { ignoreUnknownKeys = true }

        fun reposQuery(after: String?): String {
            val cursor = if (after == null) "" else ",after:${quote(after)}"
            return "query{viewer{login name repositories(first:100$cursor," +
                "ownerAffiliations:[OWNER,ORGANIZATION_MEMBER],isArchived:false," +
                "orderBy:{field:PUSHED_AT,direction:DESC})" +
                "{pageInfo{hasNextPage endCursor} " +
                "nodes{nameWithOwner url isPrivate isFork pushedAt defaultBranchRef{name}}}}}"
        }

        /**
         * A message's subject: its first line, whole. (GitHub's messageHeadline cuts a long one
         * at about 70 chars with "…" and starts messageBody with the rest, so the message is
         * read whole and split here.)
         */
        fun subjectOf(message: String): String = message.trim().substringBefore('\n').trim().take(500)

        /** A message's body: what follows its first line, trimmed. */
        fun bodyOf(message: String): String = message.trim().substringAfter('\n', "").trim().take(MAX_BODY)

        /** The query for [batch], built by the core. */
        fun detailsQuery(batch: List<Repo>): String = Native.detailsQuery(batchJson(batch, url = false))

        /** [batch] as the core reads it: `[[slug, (url,) default branch], ...]`. */
        private fun batchJson(batch: List<Repo>, url: Boolean): String = JsonArray(
            batch.map { r ->
                JsonArray(listOfNotNull(r.slug, r.url.takeIf { url }, r.defaultBranch).map { JsonPrimitive(it) })
            },
        ).toString()

        /** The most of a commit's message body kept in the snapshot, chars (as the core keeps). */
        private const val MAX_BODY = 4_000

        /**
         * The parents not read yet of [commits] (newest first), oldest first: the oldest is where
         * the default branch's history stops, the rest where a long branch's does.
         */
        fun openEnds(commits: List<Commit>): List<String> {
            val ids = commits.mapTo(HashSet()) { it.id }
            val ends = LinkedHashSet<String>()
            for (c in commits.asReversed()) for (p in c.parents) if (p !in ids) ends += p
            return ends.toList()
        }

        /** The time of the newest of [commits] with a parent not read; null when all of them were. */
        fun stopsAt(commits: List<Commit>): Long? {
            val ids = commits.mapTo(HashSet()) { it.id }
            return commits.filter { c -> c.parents.any { it !in ids } }.maxOfOrNull { it.time }
        }

        /**
         * [repo] with its clone's whole [history] added to the commits GitHub gave, so commits the
         * clone hasn't fetched yet, or can't fetch, still show.
         */
        fun withClone(repo: Repo, history: List<Commit>): Repo {
            val cloned = history.mapTo(HashSet()) { it.id }
            val newer = repo.commits.filter { it.id !in cloned }
            return repo.copy(commits = if (newer.isEmpty()) history else Tree.order(newer + history))
        }

        /**
         * [fresh] with the older history [old] had read past it kept: the commits [fresh]'s reach
         * through their parents, so a deleted branch's commits go.
         */
        fun keepDepth(fresh: Repo, old: Repo?): Repo {
            if (old == null || old.commits.size <= fresh.commits.size) return fresh
            val byId = old.commits.associateBy { it.id }
            val have = fresh.commits.mapTo(HashSet()) { it.id }
            val added = mutableListOf<Commit>()
            val todo = ArrayDeque(fresh.commits.flatMap { it.parents }.filter { it !in have })
            while (todo.isNotEmpty()) {
                val c = byId[todo.removeFirst()] ?: continue
                if (!have.add(c.id)) continue
                added += c
                todo.addAll(c.parents)
            }
            return if (added.isEmpty()) fresh else fresh.copy(commits = Tree.order(fresh.commits + added))
        }

        fun commitQuery(repo: Repo, id: String): String =
            "query{repository(owner:${quote(repo.owner)},name:${quote(repo.name)})" +
                "{object(oid:${quote(id)}){...on Commit{message additions deletions changedFilesIfAvailable}}}}"

        /** A GraphQL string literal: JSON's escaping is GraphQL's. */
        fun quote(s: String): String = JsonPrimitive(s).toString()

        /** The real transport: an HTTPS POST to GitHub's GraphQL endpoint with [token]. */
        fun https(token: String): (String) -> String = { query ->
            val body = buildJsonObject { put("query", query) }.toString().toByteArray()
            val c = URL("https://api.github.com/graphql").openConnection() as HttpURLConnection
            try {
                c.requestMethod = "POST"
                c.connectTimeout = 20_000
                c.readTimeout = 60_000
                c.doOutput = true
                c.setRequestProperty("Authorization", "bearer $token")
                c.setRequestProperty("Content-Type", "application/json")
                c.setRequestProperty("User-Agent", "gitstat-phone")
                c.outputStream.use { it.write(body) }
                val code = c.responseCode
                val stream = if (code in 200..299) c.inputStream else c.errorStream
                val text = stream?.bufferedReader()?.use { it.readText() } ?: ""
                when (code) {
                    in 200..299 -> text
                    401 -> throw GitHubException("GitHub didn't accept the token. Sign in again.", auth = true)
                    403 -> throw GitHubException("GitHub refused: ${messageOf(text) ?: "rate limit or missing access"}", fatal = true)
                    // A server error is often one query too heavy for GitHub: the rest can still be read.
                    else -> throw GitHubException("GitHub answered $code: ${messageOf(text) ?: "no details"}", fatal = code < 500)
                }
            } catch (e: IOException) {
                // No connection, or it dropped: the phone is offline rather than GitHub broken.
                throw GitHubException("No connection to GitHub", fatal = true, offline = true)
            } finally {
                c.disconnect()
            }
        }

        private fun messageOf(text: String): String? = try {
            (JSON.parseToJsonElement(text) as? JsonObject)?.str("message")
        } catch (e: Exception) {
            null
        }
    }
}

/**
 * A read that failed. [auth]: the token was refused. [fatal]: GitHub couldn't be reached or
 * refused the whole request, so the read stops instead of marking repos one by one.
 */
/** What a commit card shows beyond the tree's own [Commit]; sizes are null when GitHub didn't say. */
data class CommitDetail(val message: String, val additions: Int?, val deletions: Int?, val files: Int?)

class GitHubException(
    message: String,
    val auth: Boolean = false,
    val fatal: Boolean = auth,
    /** GitHub couldn't be reached at all, such as with no connection. */
    val offline: Boolean = false,
) : Exception(message)

/** What the core read from a details query's answer (`core/src/phone_github.rs` `details_json`). */
@Serializable
private class Details(val error: String? = null, val repos: List<Read> = emptyList())

/** One repo of [Details], named as [Repo] names its parts. */
@Serializable
private class Read(
    val problem: String? = null,
    val pushedAt: String? = null,
    val icon: String? = null,
    val defaultTip: String = "",
    val commits: List<Commit> = emptyList(),
    val checks: String = Checks.NONE.name,
    val branches: List<Branch> = emptyList(),
    val branchCount: Int = 0,
    val branchesAfter: String? = null,
    val openPrs: List<Pr> = emptyList(),
)

/** What the core read from a rest query's answer (`rest_json`). */
@Serializable
private class Rest(val error: String? = null, val branches: List<Branch> = emptyList(), val after: String? = null)

/** What the core read from a more query's answer (`more_json`). */
@Serializable
private class More(val error: String? = null, val commits: List<Commit> = emptyList())

private val EMPTY = JsonObject(emptyMap())

private fun JsonObject.obj(key: String): JsonObject = this[key] as? JsonObject ?: EMPTY
private fun JsonObject.arr(key: String): JsonArray = this[key] as? JsonArray ?: JsonArray(emptyList())
private fun JsonObject.prim(key: String): JsonPrimitive? = (this[key] as? JsonPrimitive)?.takeIf { it !is JsonNull }
private fun JsonObject.str(key: String): String? = prim(key)?.takeIf { it.isString }?.contentOrNull
private fun JsonObject.int(key: String): Int? = prim(key)?.intOrNull
private fun JsonObject.bool(key: String): Boolean = prim(key)?.booleanOrNull ?: false
