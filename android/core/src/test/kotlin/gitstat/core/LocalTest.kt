package gitstat.core

import org.eclipse.jgit.api.Git
import java.io.File
import java.nio.file.Files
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
