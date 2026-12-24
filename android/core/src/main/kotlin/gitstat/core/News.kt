package gitstat.core

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put

/**
 * What a refresh can tell about, as the PC's notifications do (Settings > Icon and badge >
 * Notifications): each kind is turned on or off on its own. The PC's "behind" needs a local
 * clone, so the phone has no such kind.
 */
enum class NewsKind(val words: String, val onByDefault: Boolean) {
    RED("A repo turns red", true),
    REVIEW("A pull request asks for your review", false),
    PR_OPENED("A pull request is opened", false),
    CHECKS("A pull request's checks fail", false),
    BRANCH("A new branch appears", false),
    COMMITS("New commits arrive on any branch", false),
}

/** One thing to tell, about [slug]: [title] says what, [text] the details. */
data class News(val kind: NewsKind, val slug: String, val title: String, val text: String) {
    /** Stable per thing told, so telling it again replaces the old notification. */
    val key: String get() = "$kind:$slug:$title"
}

/**
 * What is new in [now] since [before], of every kind. The very first read (no [before]) tells
 * nothing, as starting gitstat on the PC says nothing about what was already so; neither does a
 * repo [before] didn't have. A read that fails tells nothing and keeps what was read before it,
 * so the next that works tells what changed meanwhile. The account's own commits aren't news. Only the kinds [on] are
 * told: a pull request asking your review is told as opened when reviews aren't asked for.
 */
fun news(before: Snapshot?, now: Snapshot, on: Set<NewsKind> = NewsKind.entries.toSet()): List<News> {
    if (before == null) return emptyList()
    val was = before.repos.associateBy { it.slug }
    return now.repos.flatMap { r ->
        val old = was[r.slug]
        val never = old == null || (old.problem != null && !old.wasRead)
        if (old == null || never || r.problem != null) emptyList() else repoNews(old, r, now, on)
    }
}

/** What is new in repo [r] since [old], read in [now], of the kinds [on]. */
private fun repoNews(old: Repo, r: Repo, now: Snapshot, on: Set<NewsKind>): List<News> {
    val out = mutableListOf<News>()
    if (r.hanging.isNotEmpty() && old.hanging.isEmpty()) {
        val hanging = r.hanging
        out += News(NewsKind.RED, r.slug, "${r.name}: ${hanging.size} ${if (hanging.size == 1) "branch" else "branches"} not merged",
            hanging.joinToString(", ") { "${it.name} (+${it.notInMain})" })
    }
    // Which pull requests have news is the PC's rule (core/src/news.rs): an old one updated
    // into the list read isn't "opened", and failing again on the same commit isn't told twice.
    val byNumber = r.openPrs.associateBy { it.number }
    for ((number, what) in prNews(old.openPrs, r.openPrs, now.login, on)) {
        val p = byNumber[number] ?: continue
        out += when (what) {
            "review" -> News(NewsKind.REVIEW, r.slug, "${r.name}: #${p.number} asks for your review", p.title)
            "opened" -> News(NewsKind.PR_OPENED, r.slug, "${r.name}: #${p.number} opened", listOfNotNull(p.title, p.author.takeIf { it.isNotEmpty() }?.let { "by $it" }).joinToString(" "))
            else -> News(NewsKind.CHECKS, r.slug, "${r.name}: #${p.number} checks failing", p.title)
        }
    }
    val oldBranches = old.branches.map { it.name }.toSet() + old.defaultBranch
    // With branches left unread before, one read for the first time isn't new.
    val allRead = old.branchCount <= old.branches.size + 1
    for (b in r.branches) {
        if (allRead && b.name !in oldBranches) out += News(NewsKind.BRANCH, r.slug, "${r.name}: new branch ${b.name}", "+${b.notInMain} not on ${r.defaultBranch}")
    }
    val seen = old.commits.map { it.id }.toSet()
    // Only commits newer than the newest already seen: an older one just read for the first time isn't news.
    val newest = old.commits.maxOfOrNull { it.time } ?: 0
    val fresh = r.commits.filter { it.id !in seen && it.time > newest && (now.name.isEmpty() || it.author != now.name) }
    if (fresh.isNotEmpty()) {
        out += News(NewsKind.COMMITS, r.slug, "${r.name}: ${fresh.size} new commit${if (fresh.size == 1) "" else "s"}",
            fresh.take(3).joinToString("\n") { it.subject })
    }
    return out
}

/**
 * The pull requests in [now] with news since [before], each with what to tell: `review`,
 * `opened` or `checks`, at most one each, of the kinds [on].
 */
private fun prNews(before: List<Pr>, now: List<Pr>, login: String, on: Set<NewsKind>): List<Pair<Int, String>> {
    fun facts(list: List<Pr>) = JsonArray(list.map { p ->
        buildJsonObject {
            put("number", p.number)
            put("open", true)
            put("review", p.asks(login))
            put("failing", p.checksState == Checks.FAILING)
            put("head", p.head)
        }
    })
    val input = buildJsonObject {
        put("want", buildJsonObject {
            put("review", NewsKind.REVIEW in on)
            put("opened", NewsKind.PR_OPENED in on)
            put("checks", NewsKind.CHECKS in on)
        })
        put("old", facts(before))
        put("new", facts(now))
    }
    return Json.parseToJsonElement(Native.news(input.toString())).jsonArray.map {
        val a = it.jsonArray
        a[0].jsonPrimitive.int to a[1].jsonPrimitive.content
    }
}
