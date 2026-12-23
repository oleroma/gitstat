package gitstat.core

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

class MoreHistoryTest {
    private fun c(id: String, t: Long, vararg parents: String) = Commit(id, parents.toList(), t, id)
    private val repo = Repo("o/n", "u", false, false, "", "main")

    @Test
    fun findsWhereHistoryStopsOldestFirst() {
        // main: m3 → m2 → (m1 unread); branch b2 → (b1 unread), b1 not read either.
        val commits = listOf(c("m3", 30, "m2"), c("b2", 25, "b1"), c("m2", 20, "m1"))
        assertEquals(listOf("m1", "b1"), GitHub.openEnds(commits))
    }

    @Test
    fun readsOlderHistoryFromEachOpenEnd() {
        var asked = ""
        val gh = GitHub { q ->
            asked = q
            """{"data":{"repository":{"h0":{"history":{"nodes":[
              {"oid":"m1","committedDate":"2026-01-01T00:00:10Z","message":"one","author":{"name":"a"},"parents":{"nodes":[]}}]}}}}}"""
        }
        val before = repo.copy(commits = listOf(c("m2", 20, "m1")))
        val after = gh.more(before)
        assertEquals(listOf("m2", "m1"), after.commits.map { it.id })
        assertTrue("h0:object(oid:\"m1\")" in asked, asked)
        assertTrue("history(first:100)" in asked, asked)
    }

    @Test
    fun aCloneBehindGitHubStillShowsTheNewestCommits() {
        val github = repo.copy(commits = listOf(c("m3", 30, "m2"), c("m2", 20, "m1")))
        val clone = listOf(c("mine", 25, "m2"), c("m2", 20, "m1"), c("m1", 10))
        assertEquals(listOf("m3", "mine", "m2", "m1"), GitHub.withClone(github, clone).commits.map { it.id })
        assertEquals(clone, GitHub.withClone(repo, clone).commits)
    }

    @Test
    fun aRefreshKeepsHistoryReadFurtherButDropsDeletedBranches() {
        val old = repo.copy(commits = listOf(c("gone", 40, "x"), c("m2", 20, "m1"), c("m1", 10, "m0"), c("m0", 5)))
        val fresh = repo.copy(commits = listOf(c("m3", 30, "m2"), c("m2", 20, "m1")))
        val kept = GitHub.keepDepth(fresh, old)
        assertEquals(listOf("m3", "m2", "m1", "m0"), kept.commits.map { it.id })
    }
}
