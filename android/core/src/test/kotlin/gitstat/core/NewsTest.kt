package gitstat.core

import kotlin.test.Test
import kotlin.test.assertEquals

class NewsTest {
    private fun repo(
        prs: List<Pr> = emptyList(),
        branches: List<Branch> = emptyList(),
        commits: List<Commit> = emptyList(),
    ) = Repo("olex/a", "u", false, false, "", "main", branches = branches, openPrs = prs, commits = commits)

    private fun snap(r: Repo) = Snapshot("olex", 0, listOf(r), name = "Olex")

    @Test
    fun theFirstReadTellsNothing() {
        assertEquals(emptyList(), news(null, snap(repo(prs = listOf(Pr(1, "t", "u", false, "b"))))))
    }

    @Test
    fun anOpenedPullRequestIsToldWhenReviewsArentAskedFor() {
        val before = snap(repo(prs = listOf(Pr(1, "Old", "u", false, "old"))))
        val now = snap(repo(prs = listOf(Pr(1, "Old", "u", false, "old"), Pr(2, "New", "u", false, "feat", reviewers = listOf("olex")))))
        val told = news(before, now, setOf(NewsKind.PR_OPENED)).map { it.kind to it.title }
        assertEquals(listOf(NewsKind.PR_OPENED to "a: #2 opened"), told)
    }

    @Test
    fun anOldPullRequestUpdatedIntoTheListIsntNew() {
        val before = snap(repo(prs = listOf(Pr(5, "Five", "u", false, "five"))))
        val now = snap(repo(prs = listOf(Pr(5, "Five", "u", false, "five"), Pr(3, "Three", "u", false, "three"))))
        assertEquals(emptyList(), news(before, now).map { it.title })
    }

    @Test
    fun aFailedReadHoldsTheNewsForTheNext() {
        fun read(vararg prs: Pr) = repo(prs = prs.toList()).copy(defaultTip = "t")
        val one = Pr(1, "One", "u", false, "one")
        val before = read(one)
        val failed = before.copy(problem = "timeout")
        val after = read(one, Pr(2, "Two", "u", false, "two"))
        assertEquals(emptyList(), news(snap(before), snap(failed)))
        assertEquals(listOf("a: #2 opened"), news(snap(failed), snap(after)).map { it.title })
        // Never read before: its first read tells nothing.
        assertEquals(emptyList(), news(snap(repo().copy(problem = "timeout")), snap(after)))
    }

    @Test
    fun branchesReadForTheFirstTimeArentNew() {
        val a = Branch("a", "u", notInMain = 0, mainAhead = 1)
        val now = snap(repo(branches = listOf(a, a.copy(name = "b"))).copy(branchCount = 3))
        assertEquals(emptyList(), news(snap(repo(branches = listOf(a)).copy(branchCount = 3)), now))
        assertEquals(listOf("a: new branch b"), news(snap(repo(branches = listOf(a)).copy(branchCount = 2)), now).map { it.title })
    }

    @Test
    fun tellsEachKindOnce() {
        val before = snap(repo(
            prs = listOf(Pr(1, "Old", "u", false, "old", checks = Checks.PASSING.name)),
            commits = listOf(Commit("c1", emptyList(), 100, "first", "Ana")),
        ))
        val now = snap(repo(
            prs = listOf(
                Pr(1, "Old", "u", false, "old", checks = Checks.FAILING.name),
                Pr(2, "New", "u", false, "feat", author = "ana", reviewers = listOf("olex")),
            ),
            branches = listOf(Branch("feat", "u", notInMain = 2, mainAhead = 0)),
            commits = listOf(
                Commit("c3", listOf("c2"), 300, "mine", "Olex"),
                Commit("c2", listOf("c1"), 200, "theirs", "Ana"),
                Commit("c1", emptyList(), 100, "first", "Ana"),
            ),
        ))
        val told = news(before, now).map { it.kind to it.title }
        assertEquals(
            listOf(
                NewsKind.RED to "a: 1 branch not merged",
                NewsKind.CHECKS to "a: #1 checks failing",
                // One thing per pull request, as on the PC: a review asked comes before "opened".
                NewsKind.REVIEW to "a: #2 asks for your review",
                NewsKind.BRANCH to "a: new branch feat",
                // My own commit isn't news.
                NewsKind.COMMITS to "a: 1 new commit",
            ),
            told,
        )
        // Nothing changed, nothing to tell.
        assertEquals(emptyList(), news(now, now))
    }
}
