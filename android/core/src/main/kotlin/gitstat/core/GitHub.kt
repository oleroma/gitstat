package gitstat.core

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

    /** Reads everything; throws [GitHubException] when GitHub can't be read at all. */
    fun read(now: Long = System.currentTimeMillis()): Snapshot {
        val (who, listed) = listRepos()
        val (login, name) = who
        val repos = listed.chunked(BATCH).flatMap { batch ->
            try {
                details(batch)
            } catch (e: GitHubException) {
                if (e.fatal) throw e
                batch.map { it.copy(problem = e.message) }
            }
        }
        return Snapshot(login, now, repos, name = name)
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
        val data = ask(detailsQuery(batch))
        return batch.mapIndexed { i, repo ->
            val o = data["r$i"] as? JsonObject
                ?: return@mapIndexed repo.copy(problem = "GitHub returned nothing for this repo")
            parseDetails(repo, o)
        }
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
        val data = ask(moreQuery(repo, roots))
        val have = repo.commits.mapTo(HashSet()) { it.id }
        val added = mutableListOf<Commit>()
        roots.indices.forEach { i -> commitsOf(data.obj("repository").obj("h$i").obj("history"), have, added) }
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
        /** Repos per details query; each repo reads up to [MAX_BRANCHES] compared branches. */
        const val BATCH = 5
        const val MAX_BRANCHES = 30
        /** Commits read from the default branch, and from each other branch, for the trees. */
        const val MAIN_DEPTH = 60
        const val BRANCH_DEPTH = 25
        /** Commits read from the first open end when scrolling asks for more, and from each other one. */
        const val MORE_DEPTH = 100
        const val MORE_OTHER_DEPTH = 30
        const val MORE_ROOTS = 8
        const val MAX_OPEN = 30
        const val MAX_MERGED = 50
        const val MAX_REPO_PAGES = 10
        /** Larger repo icons are left out; the PC refuses ones over 1 MB, but these ride in every read. */
        const val MAX_ICON_BYTES = 64 * 1024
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
         * One query for [batch]. Each branch is compared with the default branch through
         * `Ref.compare(headRef:)`, whose base is the branch and head the default branch: so
         * `behindBy` counts the branch's commits the default branch doesn't have, and `aheadBy`
         * the default branch's commits the branch doesn't have.
         */
        fun detailsQuery(batch: List<Repo>): String = buildString {
            append("query{")
            batch.forEachIndexed { i, r ->
                append("r$i:repository(owner:${quote(r.owner)},name:${quote(r.name)}){pushedAt ")
                append("defaultBranchRef{target{oid ...on Commit{statusCheckRollup{state} ")
                append("history(first:$MAIN_DEPTH){nodes{$COMMIT}}}}} ")
                append("refs(refPrefix:\"refs/heads/\",first:$MAX_BRANCHES,")
                append("orderBy:{field:TAG_COMMIT_DATE,direction:DESC}){totalCount ")
                append("nodes{name target{oid ...on Commit{committedDate ")
                append("history(first:$BRANCH_DEPTH){nodes{$COMMIT}}}} ")
                append("compare(headRef:${quote(r.defaultBranch)}){aheadBy behindBy}}} ")
                append("open:pullRequests(states:OPEN,first:$MAX_OPEN,")
                append("orderBy:{field:UPDATED_AT,direction:DESC})")
                append("{nodes{number title url isDraft headRefName headRefOid isCrossRepository updatedAt author{login} ")
                append("reviewDecision mergeable reviewRequests(first:20){nodes{requestedReviewer{...on User{login}}}} ")
                append("commits(last:1){nodes{commit{statusCheckRollup{state}}}}}} ")
                append("merged:pullRequests(states:MERGED,first:$MAX_MERGED,")
                append("orderBy:{field:UPDATED_AT,direction:DESC})")
                append("{nodes{headRefName headRefOid isCrossRepository}} ")
                append("icon:object(expression:\"HEAD:.gitstat/icon.svg\"){...on Blob{text byteSize isBinary}}")
                append("} ")
            }
            append("}")
        }

        /**
         * A message's subject: its first line, whole. (GitHub's messageHeadline cuts a long one
         * at about 70 chars with "…" and starts messageBody with the rest, so the message is
         * read whole and split here.)
         */
        fun subjectOf(message: String): String = message.trim().substringBefore('\n').trim().take(500)

        /** A message's body: what follows its first line, trimmed. */
        fun bodyOf(message: String): String = message.trim().substringAfter('\n', "").trim().take(MAX_BODY)

        /** The most of a commit's message body kept in the snapshot, chars. */
        private const val MAX_BODY = 4_000

        private const val COMMIT = "oid committedDate message author{name} parents(first:3){nodes{oid}}"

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

        fun moreQuery(repo: Repo, roots: List<String>): String = buildString {
            append("query{repository(owner:${quote(repo.owner)},name:${quote(repo.name)}){")
            roots.forEachIndexed { i, id ->
                val depth = if (i == 0) MORE_DEPTH else MORE_OTHER_DEPTH
                append("h$i:object(oid:${quote(id)}){...on Commit{history(first:$depth){nodes{$COMMIT}}}} ")
            }
            append("}}")
        }

        /** Adds [history]'s commits not in [seen] to [into]. */
        private fun commitsOf(history: JsonObject, seen: MutableSet<String>, into: MutableList<Commit>) {
            for (c in history.arr("nodes")) {
                val n = c as? JsonObject ?: continue
                val id = n.str("oid") ?: continue
                if (!seen.add(id)) continue
                into += Commit(
                    id = id,
                    parents = n.obj("parents").arr("nodes").mapNotNull { (it as? JsonObject)?.str("oid") },
                    time = n.str("committedDate")?.let { seconds(it) } ?: 0,
                    subject = subjectOf(n.str("message") ?: ""),
                    author = n.obj("author").str("name") ?: "",
                    body = bodyOf(n.str("message") ?: ""),
                )
            }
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

        /** A status rollup's state as [Checks]. */
        fun checksOf(state: String?): Checks = when (state) {
            "SUCCESS" -> Checks.PASSING
            "FAILURE", "ERROR" -> Checks.FAILING
            "PENDING", "EXPECTED" -> Checks.PENDING
            else -> Checks.NONE
        }

        fun parseDetails(repo: Repo, o: JsonObject): Repo {
            val checks = checksOf(o.obj("defaultBranchRef").obj("target").obj("statusCheckRollup").str("state"))
            val open = o.obj("open").arr("nodes").mapNotNull { it as? JsonObject }
                .filter { !it.bool("isCrossRepository") }
                .mapNotNull { p ->
                    Pr(
                        number = p.int("number") ?: return@mapNotNull null,
                        title = p.str("title") ?: "",
                        url = p.str("url") ?: return@mapNotNull null,
                        draft = p.bool("isDraft"),
                        headBranch = p.str("headRefName") ?: "",
                        author = p.obj("author").str("login") ?: "",
                        updatedAt = p.str("updatedAt") ?: "",
                        review = when (p.str("reviewDecision")) {
                            "APPROVED" -> Review.APPROVED
                            "CHANGES_REQUESTED" -> Review.CHANGES_REQUESTED
                            "REVIEW_REQUIRED" -> Review.REQUIRED
                            else -> Review.NONE
                        }.name,
                        reviewers = p.obj("reviewRequests").arr("nodes").mapNotNull {
                            (it as? JsonObject)?.obj("requestedReviewer")?.str("login")
                        },
                        checks = checksOf(
                            (p.obj("commits").arr("nodes").firstOrNull() as? JsonObject)
                                ?.obj("commit")?.obj("statusCheckRollup")?.str("state"),
                        ).name,
                        conflicts = p.str("mergeable") == "CONFLICTING",
                        head = p.str("headRefOid") ?: "",
                    )
                }
            val mergedTips = o.obj("merged").arr("nodes").mapNotNull { it as? JsonObject }
                .filter { !it.bool("isCrossRepository") }
                .mapNotNull { p -> p.str("headRefName")?.let { it to (p.str("headRefOid") ?: "") } }
                .toSet()
            val refs = o.obj("refs")
            val branches = refs.arr("nodes").mapNotNull { it as? JsonObject }.mapNotNull { b ->
                val name = b.str("name") ?: return@mapNotNull null
                if (name == repo.defaultBranch) return@mapNotNull null
                val cmp = b.obj("compare")
                val target = b.obj("target")
                val oid = target.str("oid") ?: ""
                Branch(
                    name = name,
                    url = "${repo.url}/tree/${name.split('/').joinToString("/") { encode(it) }}",
                    notInMain = cmp.int("behindBy") ?: 0,
                    mainAhead = cmp.int("aheadBy") ?: 0,
                    committedAt = target.str("committedDate") ?: "",
                    pr = open.firstOrNull { it.headBranch == name },
                    mergedByPr = oid.isNotEmpty() && (name to oid) in mergedTips,
                    tip = oid,
                )
            }
            val seen = HashSet<String>()
            val commits = mutableListOf<Commit>()
            val histories = listOf(o.obj("defaultBranchRef").obj("target")) +
                refs.arr("nodes").mapNotNull { (it as? JsonObject)?.obj("target") }
            for (t in histories) commitsOf(t.obj("history"), seen, commits)
            val iconBlob = o.obj("icon")
            val icon = iconBlob.str("text")?.takeIf {
                !iconBlob.bool("isBinary") && (iconBlob.int("byteSize") ?: 0) <= MAX_ICON_BYTES
            }
            return repo.copy(
                pushedAt = o.str("pushedAt") ?: repo.pushedAt,
                icon = icon,
                defaultTip = o.obj("defaultBranchRef").obj("target").str("oid") ?: "",
                commits = Tree.order(commits),
                checks = checks.name,
                branches = branches,
                branchCount = refs.int("totalCount") ?: (branches.size + 1),
                openPrs = open,
                problem = null,
            )
        }

        private fun seconds(iso: String): Long? =
            runCatching { java.time.Instant.parse(iso).epochSecond }.getOrNull()

        private fun encode(s: String) = java.net.URLEncoder.encode(s, "UTF-8").replace("+", "%20")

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
                    else -> throw GitHubException("GitHub answered $code: ${messageOf(text) ?: "no details"}", fatal = true)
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

private val EMPTY = JsonObject(emptyMap())

private fun JsonObject.obj(key: String): JsonObject = this[key] as? JsonObject ?: EMPTY
private fun JsonObject.arr(key: String): JsonArray = this[key] as? JsonArray ?: JsonArray(emptyList())
private fun JsonObject.prim(key: String): JsonPrimitive? = (this[key] as? JsonPrimitive)?.takeIf { it !is JsonNull }
private fun JsonObject.str(key: String): String? = prim(key)?.takeIf { it.isString }?.contentOrNull
private fun JsonObject.int(key: String): Int? = prim(key)?.intOrNull
private fun JsonObject.bool(key: String): Boolean = prim(key)?.booleanOrNull ?: false
