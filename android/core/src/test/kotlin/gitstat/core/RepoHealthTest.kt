package gitstat.core

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

class RepoHealthTest {
    private fun branch(name: String, ahead: Int, behind: Int = 0, pr: Pr? = null, merged: Boolean = false) =
        Branch(name, "", ahead, behind, pr = pr, mergedByPr = merged)

    @Test
    fun branchesGoByFateAndDaysCountCommits() {
        val now = 100L * 86_400
        val pr = Pr(7, "Add it", "", false, "feature")
        val repo = Repo(
            "o/r", "", false, false, "", "main",
            branches = listOf(branch("feature", 2, pr = pr), branch("old", 0), branch("lost", 3, behind = 4), branch("squashed", 1, merged = true)),
            openPrs = listOf(pr),
            commits = listOf(
                Commit("a", listOf("b"), now - 10, "today"),
                Commit("b", listOf("c"), now - 86_400 - 5, "yesterday"),
                Commit("c", emptyList(), now - 40L * 86_400, "long ago"),
            ),
        )
        val h = RepoHealth.of(repo, now)
        assertEquals(listOf("feature"), h.fates[Fate.IN_REVIEW]?.map { it.name })
        assertEquals(listOf("lost"), h.fates[Fate.HANGING]?.map { it.name })
        assertEquals(setOf("old", "squashed"), h.fates[Fate.MERGED]?.map { it.name }?.toSet())
        assertEquals(1, h.days[HEALTH_DAYS - 1])
        assertEquals(1, h.days[HEALTH_DAYS - 2])
        assertEquals(2, h.total)
        assertEquals(2, h.prs[0].ahead)
        assertEquals(listOf("lost"), h.behind.map { it.name })
        assertTrue(!h.partial)
        assertEquals("2 commits in 30 days, on 2 days", h.activityWords())
    }
}

class PartialActivityTest {
    @Test
    fun aBranchCutShortMakesTheCountPartial() {
        val now = 100L * 86_400
        val commits = listOf(
            Commit("m2", listOf("m1"), now - 10, "main's newest"),
            Commit("b1", listOf("b0"), now - 86_400, "a branch, its parent not read"),
            Commit("m1", emptyList(), now - 60L * 86_400, "main's first"),
        )
        val repo = Repo("o/r", "", false, false, "", "main", commits = commits)
        assertTrue(RepoHealth.of(repo, now).partial)
    }
}

class MessageSplitTest {
    @Test
    fun longSubjectsStayWhole() {
        val subject = "Phone stack view: the open card stays put with three commits above and at least three below"
        val m = "$subject\n\nWhy it moved.\nMore.\n"
        assertEquals(subject, GitHub.subjectOf(m))
        assertEquals("Why it moved.\nMore.", GitHub.bodyOf(m))
        assertEquals("", GitHub.bodyOf("Just a subject"))
    }
}
