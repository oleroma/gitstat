package gitstat.core

import com.sun.net.httpserver.HttpServer
import org.eclipse.jgit.api.Git
import org.eclipse.jgit.transport.CredentialItem
import org.eclipse.jgit.transport.URIish
import java.io.File
import java.net.InetSocketAddress
import java.nio.file.Files
import java.util.concurrent.CopyOnWriteArrayList
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue

class LocalTest {
    private val root: File = Files.createTempDirectory("gitstat-local").toFile()

    init {
        Local.setUp(File(root, ".home"))
    }

    private fun commit(git: Git, file: String, text: String, message: String) {
        File(git.repository.workTree, file).writeText(text)
        git.add().addFilepattern(file).call()
        git.commit().setMessage(message).setAuthor("Olex", "o@x").setCommitter("Olex", "o@x").call()
    }

    /** A remote with one commit on main, and a clone of it at dev/app. */
    private fun cloned(): Pair<Git, Git> {
        val remote = Git.init().setDirectory(File(root, "remote")).setInitialBranch("main").call()
        commit(remote, "a.txt", "1", "First")
        val dev = File(root, "dev")
        val clone = Git.cloneRepository().setURI(remote.repository.directory.toURI().toString())
            .setDirectory(File(dev, "app")).call()
        return remote to clone
    }

    @Test
    fun aFreshCloneIsCurrent() {
        val (_, clone) = cloned()
        val s = Local.check(File(root, "dev"), clone.repository.workTree, token = null)
        assertNull(s.error, s.error)
        assertEquals("app", s.name)
        assertEquals("main", s.branch)
        assertEquals("main", s.trunk)
        assertTrue(s.synced, s.label)
        assertEquals("✓ current", s.label)
        assertEquals(Tone.GREEN, s.tone)
    }

    @Test
    fun readsAheadBehindDirtyStashedAndUnpushed() {
        val (remote, clone) = cloned()
        commit(clone, "b.txt", "2", "Local work")
        commit(remote, "c.txt", "3", "Remote work")
        val dev = File(root, "dev")
        // Fetching from a file remote needs no token.
        val fetched = Local.check(dev, clone.repository.workTree, token = null, fetch = true)
        assertEquals(1, fetched.ahead)
        assertEquals(1, fetched.behind)
        assertEquals(Tone.RED, fetched.tone)
        File(clone.repository.workTree, "a.txt").writeText("changed")
        clone.stashCreate().call()
        File(clone.repository.workTree, "new.txt").writeText("x")
        clone.branchCreate().setName("wip").call()
        clone.checkout().setName("wip").call()
        commit(clone, "w.txt", "w", "Wip")
        clone.checkout().setName("main").call()
        val s = Local.check(dev, clone.repository.workTree, token = null, fetch = false)
        assertTrue(s.dirty)
        assertEquals(1, s.stashes)
        assertEquals(listOf("wip"), s.unpushed)
        assertEquals("⬆1 ⬇1 diverged dirty wip unpushed 1 stashed", s.label)
    }

    @Test
    fun findsReposAndTheirGitHubSlugs() {
        cloned()
        val found = Local.find(File(root, "dev"))
        assertEquals(listOf("app"), found.map { it.name })
        assertEquals("olex/gitstat", Local.slugOf("https://github.com/olex/gitstat.git"))
        assertEquals("olex/gitstat", Local.slugOf("git@github.com:olex/gitstat.git"))
        assertEquals("olex/my.repo", Local.slugOf("https://github.com/olex/my.repo"))
        assertNull(Local.slugOf("https://gitlab.com/olex/gitstat"))
    }

    @Test
    fun tellsGitHubFromSitesNamedLikeIt() {
        assertNull(Local.slugOf("https://notgithub.com/olex/gitstat"))
        assertNull(Local.slugOf("https://github.com.example/olex/gitstat"))
        assertNull(Local.slugOf(null))
        assertEquals("olex/gitstat", Local.slugOf("https://olex@github.com/olex/gitstat"))
    }

    /** The token given to a server at [uri] that asks for a login, or null. */
    private fun tokenFor(uri: String): String? {
        val user = CredentialItem.Username()
        val password = CredentialItem.Password()
        val given = Local.GitHubCredentials("secret").get(URIish(uri), user, password)
        return if (given) password.value.concatToString() else null
    }

    @Test
    fun onlyGitHubGetsTheToken() {
        assertEquals("secret", tokenFor("https://github.com/olex/gitstat.git"))
        assertNull(tokenFor("http://github.com/olex/gitstat.git"))
        assertNull(tokenFor("https://gitlab.com/olex/gitstat.git"))
        assertNull(tokenFor("https://github.com.example/olex/gitstat.git"))
    }

    @Test
    fun anotherServerThatAsksForALoginGetsNothing() {
        val (_, clone) = cloned()
        val logins = CopyOnWriteArrayList<String>()
        val server = HttpServer.create(InetSocketAddress("127.0.0.1", 0), 0)
        server.createContext("/") { call ->
            call.requestHeaders.getFirst("Authorization")?.let { logins += it }
            call.responseHeaders.add("WWW-Authenticate", "Basic realm=\"x\"")
            call.sendResponseHeaders(401, -1)
            call.close()
        }
        server.start()
        try {
            setConfig(clone, "remote", "origin", "url", "http://127.0.0.1:${server.address.port}/a/b.git")
            val s = Local.check(File(root, "dev"), clone.repository.workTree, token = "secret")
            assertTrue(s.fetchFailed, s.label)
            assertEquals(emptyList(), logins)
        } finally {
            server.stop(0)
        }
    }

    private fun setConfig(git: Git, section: String, sub: String?, name: String, value: String) {
        git.repository.config.apply { setString(section, sub, name, value); save() }
    }

    @Test
    fun aConfigThatCouldRunAProgramIsRefused() {
        val (_, clone) = cloned()
        val marker = File(root, "ran")
        commit(clone, ".gitattributes", "*.txt filter=x\n", "Attributes")
        setConfig(clone, "filter", "x", "clean", "touch '${marker.path}'; cat")
        File(clone.repository.workTree, "a.txt").writeText("2")
        val s = Local.check(File(root, "dev"), clone.repository.workTree, token = null)
        assertEquals("unsafe .git/config (filter.x.clean): not checked", s.error)
        assertFalse(marker.exists())
    }

    @Test
    fun aConfigThatRedirectsAFetchIsReadButNotFetched() {
        val (remote, clone) = cloned()
        commit(remote, "c.txt", "3", "Remote work")
        setConfig(clone, "http", null, "proxy", "http://127.0.0.1:1")
        val s = Local.check(File(root, "dev"), clone.repository.workTree, token = null, fetch = true)
        assertEquals("⚠ unsafe .git/config (http.proxy): not fetched", s.label)
        assertTrue(s.fetchFailed)
        assertEquals(0, s.behind)
    }

    @Test
    fun aBranchDeletedOnTheRemoteGoesHereToo() {
        val (remote, clone) = cloned()
        remote.branchCreate().setName("wip").call()
        val dev = File(root, "dev")
        Local.check(dev, clone.repository.workTree, token = null, fetch = true)
        clone.checkout().setName("wip").setCreateBranch(true).setStartPoint("origin/wip").call()
        assertEquals("✓ current", Local.check(dev, clone.repository.workTree, token = null, fetch = true).label)
        remote.branchDelete().setBranchNames("wip").setForce(true).call()
        val s = Local.check(dev, clone.repository.workTree, token = null, fetch = true)
        assertNull(clone.repository.exactRef("refs/remotes/origin/wip"))
        assertEquals("no upstream", s.label)
    }

    @Test
    fun aRepoWithNoRemoteOrNoCommitsReadsAsOnThePc() {
        val git = Git.init().setDirectory(File(root, "dev/new")).setInitialBranch("main").call()
        val dev = File(root, "dev")
        File(git.repository.workTree, "a.txt").writeText("1")
        assertEquals("no upstream dirty", Local.check(dev, git.repository.workTree, token = null).label)
        commit(git, "a.txt", "1", "First")
        git.branchCreate().setName("wip").call()
        assertEquals("no upstream", Local.check(dev, git.repository.workTree, token = null).label)
    }

    @Test
    fun readsTheWholeHistoryForTheTree() {
        val (remote, clone) = cloned()
        commit(remote, "c.txt", "3", "Second\n\nWith a body")
        clone.fetch().call()
        commit(clone, "b.txt", "2", "Local")
        val h = Local.history(clone.repository.workTree)
        assertEquals(3, h.size)
        assertEquals(setOf("First", "Second", "Local"), h.map { it.subject }.toSet())
        assertEquals("With a body", h.first { it.subject == "Second" }.body)
        assertFalse(h.any { c -> c.parents.any { p -> h.none { it.id == p } } })
    }

    @Test
    fun clonesWithItsWholeHistory() {
        val (remote, _) = cloned()
        commit(remote, "c.txt", "3", "Second")
        val dir = File(root, "dev/copy")
        Local.clone(remote.repository.directory.toURI().toString(), dir, token = null)
        assertEquals(2, Local.history(dir).size)
        assertTrue(Local.check(File(root, "dev"), dir, token = null, fetch = false).synced)
    }
}
