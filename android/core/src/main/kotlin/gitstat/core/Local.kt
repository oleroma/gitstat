package gitstat.core

import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import org.eclipse.jgit.api.Git
import org.eclipse.jgit.lib.BranchTrackingStatus
import org.eclipse.jgit.lib.Config
import org.eclipse.jgit.lib.Constants
import org.eclipse.jgit.lib.Repository
import org.eclipse.jgit.lib.RepositoryState
import org.eclipse.jgit.revwalk.RevCommit
import org.eclipse.jgit.revwalk.RevSort
import org.eclipse.jgit.revwalk.RevWalk
import org.eclipse.jgit.storage.file.FileBasedConfig
import org.eclipse.jgit.storage.file.FileRepositoryBuilder
import org.eclipse.jgit.transport.CredentialItem
import org.eclipse.jgit.transport.URIish
import org.eclipse.jgit.transport.UsernamePasswordCredentialsProvider
import org.eclipse.jgit.util.FS
import org.eclipse.jgit.util.SystemReader
import java.io.File

/**
 * A repo cloned on the phone, read as the PC reads its own (`src/git.rs` `RepoStatus`): where it
 * stands against its remote, what's only local, and its state's short text.
 */
@Serializable
data class LocalStatus(
    /** Its folder, absolute. */
    val path: String,
    /** Its name: its path below the watched folder. */
    val name: String,
    /** `owner/name` of its GitHub origin, or null when it has none. */
    val slug: String? = null,
    val ahead: Int = 0,
    val behind: Int = 0,
    val dirty: Boolean = false,
    val hasUpstream: Boolean = false,
    val error: String? = null,
    /** The error came from the fetch: the local state beside it still holds. */
    val fetchFailed: Boolean = false,
    /** A rebase, merge, cherry-pick, revert or bisect left half done, such as `rebasing 3/7`. */
    val operation: String? = null,
    /** HEAD isn't on a branch: its short commit id. */
    val detached: String? = null,
    val branch: String? = null,
    /** The default branch's own name, when known. */
    val trunk: String? = null,
    /** Other local branches with commits no remote has, by name. */
    val unpushed: List<String> = emptyList(),
    val stashes: Int = 0,
    /** The newest commit on any branch, seconds since 1970. */
    val lastCommit: Long = 0,
) {
    /** Its state in words, colour and sync, worked out by the PC's own code (`core/src/status.rs`). */
    @kotlinx.serialization.Transient
    private val words: Words = Words.of(this)

    val synced: Boolean get() = words.synced

    /** The PC's colours: red needs you (behind, diverged, half done, an error), amber is only local work. */
    val tone: Tone get() = words.tone

    /** Short text such as `⬆2 ⬇1 diverged dirty` or `✓ current`, word for word the PC's. */
    val label: String get() = words.label

    val offTrunk: Boolean
        get() = detached != null || (branch != null && trunk != null && branch != trunk)

    private class Words(val label: String, val synced: Boolean, val tone: Tone) {
        companion object {
            fun of(s: LocalStatus): Words {
                val input = buildJsonObject {
                    put("ahead", s.ahead)
                    put("behind", s.behind)
                    put("dirty", s.dirty)
                    put("has_upstream", s.hasUpstream)
                    put("error", s.error)
                    put("operation", s.operation)
                    put("detached", s.detached)
                    put("unpushed", JsonArray(s.unpushed.map { JsonPrimitive(it) }))
                    put("stashes", s.stashes)
                }
                val out = Json.parseToJsonElement(Native.status(input.toString())).jsonObject
                val tone = when (out["tone"]!!.jsonPrimitive.content) {
                    "green" -> Tone.GREEN
                    "amber" -> Tone.AMBER
                    else -> Tone.RED
                }
                return Words(out["label"]!!.jsonPrimitive.content, out["synced"]!!.jsonPrimitive.boolean, tone)
            }
        }
    }
}

enum class Tone { GREEN, AMBER, RED }

/** Finds, reads, fetches and clones the repos on the phone. */
object Local {
    /** How deep [find] looks, as the PC's default. */
    const val DEPTH = 3
    /** The most commits a clone's tree reads: its whole history, short of a huge repo's. */
    const val MAX_HISTORY = 20_000

    /** Folders never walked into, as the PC's walk. */
    private val SKIP = setOf(
        "node_modules", "target", "build", "dist", "out", ".venv", "venv", "__pycache__", "vendor", "bin", "obj",
    )

    /**
     * Keeps JGit from running a `git` program to find system config, which a phone doesn't
     * have, and keeps its own config in [home]. Call once before anything else here.
     */
    fun setUp(home: File) {
        home.mkdirs()
        val base = SystemReader.getInstance()
        SystemReader.setInstance(object : SystemReader() {
            override fun getHostname(): String = base.hostname
            override fun getenv(variable: String?): String? = base.getenv(variable)
            override fun getProperty(key: String?): String? =
                if (key == "user.home") home.absolutePath else base.getProperty(key)
            override fun openUserConfig(parent: Config?, fs: FS?): FileBasedConfig =
                FileBasedConfig(parent, File(home, ".gitconfig"), fs)
            override fun openSystemConfig(parent: Config?, fs: FS?): FileBasedConfig = Empty(parent, fs)
            override fun openJGitConfig(parent: Config?, fs: FS?): FileBasedConfig =
                FileBasedConfig(parent, File(home, "jgit.config"), fs)
            override fun getCurrentTime(): Long = base.currentTime
            override fun getTimezone(time: Long): Int = base.getTimezone(time)
        })
    }

    private class Empty(parent: Config?, fs: FS?) : FileBasedConfig(parent, null, fs) {
        override fun load() {}
        override fun isOutdated(): Boolean = false
    }

    /** Every repo under [root], at most [depth] folders down; a repo's own folders aren't walked. */
    fun find(root: File, depth: Int = DEPTH): List<File> {
        val found = mutableListOf<File>()
        fun walk(dir: File, left: Int) {
            if (File(dir, ".git").exists()) {
                found += dir
                return
            }
            if (left == 0) return
            dir.listFiles()?.filter { it.isDirectory && !it.name.startsWith('.') && it.name.lowercase() !in SKIP }
                ?.sortedBy { it.name.lowercase() }
                ?.forEach { walk(it, left - 1) }
        }
        walk(root, depth)
        return found
    }

    /** [repo]'s name below [root], with `/` between folders. */
    fun nameOf(root: File, repo: File): String =
        repo.absoluteFile.relativeToOrNull(root.absoluteFile)?.invariantSeparatorsPath?.ifEmpty { repo.name } ?: repo.name

    /** `owner/name` of a GitHub address, in any of its forms, or null. */
    fun slugOf(url: String?): String? = url?.let { Native.slug(it) }?.ifEmpty { null }

    /** Gives the GitHub token to GitHub alone, over https: any other server that asks gets nothing. */
    internal class GitHubCredentials(token: String) : UsernamePasswordCredentialsProvider("x-access-token", token) {
        override fun get(uri: URIish, vararg items: CredentialItem): Boolean =
            uri.scheme.equals("https", ignoreCase = true) && uri.host.equals("github.com", ignoreCase = true) &&
                super.get(uri, *items)
    }

    private fun credentials(token: String?) = token?.let { GitHubCredentials(it) }

    /** What may run in a repo, from its own config, worked out by the PC's code (`core/src/repo_config.rs`). */
    private class Guard(val read: Boolean, val fetch: Boolean, val warning: String?) {
        companion object {
            fun of(config: Config): Guard {
                val entries = config.sections.flatMap { section ->
                    (config.getSubsections(section) + null).flatMap { sub ->
                        config.getNames(section, sub).flatMap { name ->
                            val key = listOfNotNull(section, sub, name).joinToString(".")
                            config.getStringList(section, sub, name).map { JsonArray(listOf(JsonPrimitive(key), JsonPrimitive(it))) }
                        }
                    }
                }
                val out = Json.parseToJsonElement(Native.guard(JsonArray(entries).toString())).jsonObject
                return Guard(
                    read = out["read"]!!.jsonPrimitive.boolean,
                    fetch = out["fetch"]!!.jsonPrimitive.boolean,
                    warning = out["warning"]!!.jsonPrimitive.contentOrNull,
                )
            }
        }
    }

    /**
     * Reads [dir] (a repo under [root]): fetched first from its origin when [token] is given,
     * as the PC fetches before it reads. A repo whose config could run a program or send the
     * fetch elsewhere isn't fetched, or not even read. Never throws: what fails is the
     * status's error.
     */
    fun check(root: File, dir: File, token: String?, fetch: Boolean = token != null): LocalStatus {
        val name = nameOf(root, dir)
        return try {
            Git.open(dir).use { git ->
                val repo = git.repository
                val slug = slugOf(repo.config.getString("remote", "origin", "url"))
                val guard = Guard.of(repo.config)
                if (!guard.read) return LocalStatus(path = dir.absolutePath, name = name, slug = slug, error = guard.warning)
                var fetchError = guard.warning
                if (fetch && guard.fetch && repo.config.getSubsections("remote").contains("origin")) {
                    try {
                        // Pruned, as the PC's: a branch deleted on GitHub goes here too.
                        git.fetch().setRemote("origin").setRemoveDeletedRefs(true)
                            .setCredentialsProvider(credentials(token)).setTimeout(60).call()
                    } catch (e: Exception) {
                        fetchError = e.message ?: e.javaClass.simpleName
                    }
                }
                read(git, dir.absolutePath, name, slug).let {
                    if (fetchError != null) it.copy(error = fetchError, fetchFailed = true) else it
                }
            }
        } catch (e: Exception) {
            LocalStatus(path = dir.absolutePath, name = name, error = e.message ?: e.javaClass.simpleName)
        }
    }

    private fun read(git: Git, path: String, name: String, slug: String?): LocalStatus {
        val repo = git.repository
        val full = repo.fullBranch
        val onBranch = full?.startsWith(Constants.R_HEADS) == true
        val branch = if (onBranch) Repository.shortenRefName(full) else null
        val head = repo.resolve(Constants.HEAD)
        val detached = if (!onBranch && head != null) head.abbreviate(7).name() else null
        val tracking = branch?.let { BranchTrackingStatus.of(repo, it) }
        val dirty = !git.status().call().isClean
        val remotes = repo.refDatabase.getRefsByPrefix(Constants.R_REMOTES)
        // With no remote at all there is nowhere to push, which "no upstream" already says.
        val unpushed = if (remotes.isEmpty()) emptyList() else repo.refDatabase.getRefsByPrefix(Constants.R_HEADS)
            .map { Repository.shortenRefName(it.name) }
            .filter { it != branch && unpushed(repo, it, remotes.map { r -> r.objectId }) }
        return LocalStatus(
            path = path,
            name = name,
            slug = slug,
            ahead = tracking?.aheadCount ?: 0,
            behind = tracking?.behindCount ?: 0,
            dirty = dirty,
            hasUpstream = tracking != null,
            operation = operation(repo),
            detached = detached,
            branch = branch,
            trunk = trunk(repo),
            unpushed = unpushed,
            stashes = runCatching { git.stashList().call().size }.getOrDefault(0),
            lastCommit = newest(repo),
        )
    }

    /**
     * A branch other than the checked-out one holds commits no remote has: ahead of its
     * upstream, or never pushed. One whose upstream is gone, as after a merged pull request,
     * doesn't count.
     */
    private fun unpushed(repo: Repository, branch: String, remotes: List<org.eclipse.jgit.lib.ObjectId?>): Boolean {
        val tracking = BranchTrackingStatus.of(repo, branch)
        if (tracking != null) return tracking.aheadCount > 0
        if (repo.config.getString("branch", branch, "merge") != null) return false
        val tip = repo.resolve(Constants.R_HEADS + branch) ?: return false
        RevWalk(repo).use { walk ->
            walk.markStart(walk.parseCommit(tip))
            for (id in remotes) if (id != null) runCatching { walk.markUninteresting(walk.parseCommit(id)) }
            return walk.next() != null
        }
    }

    private fun operation(repo: Repository): String? = when (repo.repositoryState) {
        RepositoryState.REBASING, RepositoryState.REBASING_REBASING, RepositoryState.REBASING_MERGE,
        RepositoryState.REBASING_INTERACTIVE, RepositoryState.APPLY -> {
            val dir = listOf("rebase-merge", "rebase-apply").map { File(repo.directory, it) }.firstOrNull { it.isDirectory }
            val at = dir?.let { d -> listOf("msgnum", "next").firstNotNullOfOrNull { File(d, it).takeIf { f -> f.isFile }?.readText()?.trim() } }
            val of = dir?.let { d -> listOf("end", "last").firstNotNullOfOrNull { File(d, it).takeIf { f -> f.isFile }?.readText()?.trim() } }
            if (at != null && of != null) "rebasing $at/$of" else "rebasing"
        }
        RepositoryState.MERGING, RepositoryState.MERGING_RESOLVED -> "merging"
        RepositoryState.CHERRY_PICKING, RepositoryState.CHERRY_PICKING_RESOLVED -> "cherry-picking"
        RepositoryState.REVERTING, RepositoryState.REVERTING_RESOLVED -> "reverting"
        RepositoryState.BISECTING -> "bisecting"
        else -> null
    }

    /** The default branch: where origin's HEAD points, else main or master. */
    private fun trunk(repo: Repository): String? {
        repo.exactRef("refs/remotes/origin/HEAD")?.takeIf { it.isSymbolic }?.target?.name
            ?.removePrefix("refs/remotes/origin/")?.let { return it }
        return listOf("main", "master").firstOrNull { repo.exactRef(Constants.R_HEADS + it) != null }
    }

    private fun newest(repo: Repository): Long = RevWalk(repo).use { walk ->
        repo.refDatabase.getRefsByPrefix(Constants.R_REFS).mapNotNull { ref ->
            runCatching { walk.parseCommit(ref.objectId).commitTime.toLong() }.getOrNull()
        }.maxOrNull() ?: 0
    }

    /**
     * [dir]'s commits for its tree: every branch, local and its origin's, newest first with
     * children before parents, up to [MAX_HISTORY].
     */
    fun history(dir: File): List<Commit> = Git.open(dir).use { git ->
        val repo = git.repository
        RevWalk(repo).use { walk ->
            walk.sort(RevSort.TOPO)
            walk.sort(RevSort.COMMIT_TIME_DESC, true)
            val refs = repo.refDatabase.getRefsByPrefix(Constants.R_HEADS) +
                repo.refDatabase.getRefsByPrefix(Constants.R_REMOTES)
            for (ref in refs) runCatching { walk.markStart(walk.parseCommit(ref.objectId)) }
            val out = mutableListOf<Commit>()
            for (c in walk) {
                out += commitOf(c)
                if (out.size >= MAX_HISTORY) break
            }
            Tree.order(out)
        }
    }

    private fun commitOf(c: RevCommit) = Commit(
        id = c.name,
        parents = c.parents.map { it.name },
        time = c.commitTime.toLong(),
        subject = GitHub.subjectOf(c.fullMessage),
        author = c.authorIdent?.name ?: "",
        body = GitHub.bodyOf(c.fullMessage),
    )

    /** Clones [url] into [dir] with its whole history; throws when it can't. */
    fun clone(url: String, dir: File, token: String?) {
        Git.cloneRepository()
            .setURI(url)
            .setDirectory(dir)
            .setCredentialsProvider(credentials(token))
            .setCloneAllBranches(true)
            .setTimeout(120)
            .call()
            .use { git ->
                // Shared storage keeps no file modes: without this every file would read as changed.
                git.repository.config.apply { setBoolean("core", null, "filemode", false); save() }
            }
    }
}
