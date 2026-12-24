package gitstat.core

import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonPrimitive

/** A commit as the tree needs it. [time] is in seconds since 1970. */
@Serializable
data class Commit(
    val id: String,
    val parents: List<String>,
    val time: Long,
    val subject: String,
    val author: String = "",
    /** The rest of its message past the subject, trimmed: "" when it has none (or wasn't read). */
    val body: String = "",
)

/** What a dot's colour says, as on the PC (src/graph.rs `Class` and the PR states). */
enum class Ink {
    /** On the default branch's first-parent line. */
    TRUNK,

    /** Merged into the default branch. */
    MERGED,

    /** On a branch with an open pull request. */
    PR_OPEN,

    /** On a branch with a draft pull request. */
    PR_DRAFT,

    /** On a branch of its own, coloured by a hue hashed from its name ([Tree.hue]). */
    BRANCH,
}

data class Node(val lane: Int, val ink: Ink, val branch: Int?, val merge: Boolean)

/**
 * A noodle from a child down to one of its parents: it leaves the child, bends into lane
 * [via], runs along it and bends into the parent. [parentRow] is null while the parent isn't
 * loaded: the noodle runs on past the last row.
 */
data class Edge(
    val childRow: Int,
    val childLane: Int,
    val via: Int,
    val parentRow: Int?,
    val parentLane: Int?,
    val first: Boolean,
)

/** What the core's layout answers (`core/src/phone.rs` `layout_json`). */
@Serializable
private class Laid(val width: Int, val branches: List<String>, val nodes: IntArray, val edges: IntArray)

/** A piece of a noodle, in rows and lanes. [curve]: an S-bend between lanes. */
data class Seg(val row1: Float, val lane1: Float, val row2: Float, val lane2: Float, val curve: Boolean)

/**
 * A repo's history laid out as on the PC, by the PC's own code (`core/src/graph.rs`, through
 * [Native]): a lane per line of development, a row per commit, newest first. Lane 0 is the
 * default branch, so the trunk is the straight line.
 */
class Tree private constructor(
    val nodes: List<Node>,
    val edges: List<Edge>,
    val branches: List<String>,
    /** The most lanes any row used. */
    val width: Int,
) {
    val rows: Int get() = nodes.size

    fun inkOf(row: Int): Ink = nodes[row].ink

    /** The hue index of [row]'s branch, `0 until n`, stable across runs (FNV-1a, as on the PC). */
    fun hueOf(row: Int, n: Int): Int {
        val node = nodes[row]
        return node.branch?.let { hue(branches[it], n) } ?: (node.lane % n)
    }

    companion object {
        fun hue(name: String, n: Int): Int {
            var h = 0x811c9dc5.toInt()
            for (b in name.toByteArray()) {
                h = h xor (b.toInt() and 0xff)
                h *= 0x01000193
            }
            return ((h.toLong() and 0xffffffffL) % n.coerceAtLeast(1)).toInt()
        }

        /** The noodle as straight runs and bends; one still waiting for its parent ends at [lastRow]. */
        fun segments(e: Edge, lastRow: Int): List<Seg> {
            val r1 = e.childRow
            val l1 = e.childLane
            val r2 = e.parentRow ?: maxOf(lastRow, r1 + 1)
            val l2 = e.parentLane ?: e.via
            val v = e.via
            fun seg(a: Int, la: Int, b: Int, lb: Int, curve: Boolean) =
                Seg(a.toFloat(), la.toFloat(), b.toFloat(), lb.toFloat(), curve)
            if (r2 <= r1 + 1) return listOf(seg(r1, l1, r2, l2, l1 != l2))
            val out = mutableListOf<Seg>()
            var atRow = r1
            var atLane = l1
            if (l1 != v) {
                out += seg(atRow, atLane, r1 + 1, v, true)
                atRow = r1 + 1
                atLane = v
            }
            val bend = if (l2 != v) r2 - 1 else r2
            if (atRow < bend) {
                out += seg(atRow, atLane, bend, v, false)
                atRow = bend
            }
            if (l2 != v) out += seg(atRow, atLane, r2, l2, true)
            return out
        }

        /**
         * Lays out [commits], which must be in [order], with the PC's own layout: the shared
         * Rust core's (`core/src/graph.rs`), so both draw every tree alike. [tips] names the
         * branches at each commit; [prs] gives a branch's PR, open or draft, by branch name.
         */
        fun layout(
            commits: List<Commit>,
            tips: Map<String, List<String>>,
            defaultBranch: String,
            defaultTip: String?,
            prs: Map<String, Pr> = emptyMap(),
        ): Tree {
            // Written straight out: thousands of commits, so no JSON tree on the way in either.
            val input = StringBuilder(commits.size * 100)
            fun str(v: String) = input.append(JsonPrimitive(v).toString())
            fun strs(list: List<String>) {
                input.append('[')
                list.forEachIndexed { i, v -> if (i > 0) input.append(','); str(v) }
                input.append(']')
            }
            input.append("{\"default_branch\":"); str(defaultBranch)
            input.append(",\"default_tip\":"); if (defaultTip == null) input.append("null") else str(defaultTip)
            input.append(",\"tips\":[")
            var first = true
            for ((id, names) in tips) {
                if (!first) input.append(',')
                first = false
                input.append('['); str(id); input.append(','); strs(names); input.append(']')
            }
            input.append("],\"commits\":[")
            commits.forEachIndexed { i, c ->
                if (i > 0) input.append(',')
                input.append('['); str(c.id); input.append(','); strs(c.parents); input.append(']')
            }
            input.append("]}")
            // Decoded straight into int arrays: no JSON tree, no boxed numbers.
            val out = Json.decodeFromString<Laid>(Native.layout(input.toString()))
            val branches = out.branches
            val n = out.nodes
            val e = out.edges
            val nodes = List(n.size / 4) { i ->
                val branch = n[4 * i + 2].takeIf { it >= 0 }
                // A PR colours only commits still just on its branch, as on the PC (PrColors::of_node).
                val pr = branch?.let { prs[branches[it]] }
                val ink = when (n[4 * i + 1]) {
                    0 -> Ink.TRUNK
                    1 -> Ink.MERGED
                    else -> if (pr == null) Ink.BRANCH else if (pr.draft) Ink.PR_DRAFT else Ink.PR_OPEN
                }
                Node(n[4 * i], ink, branch, n[4 * i + 3] == 1)
            }
            val edges = List(e.size / 6) { i ->
                val k = 6 * i
                Edge(e[k], e[k + 1], e[k + 2], e[k + 3].takeIf { it >= 0 }, e[k + 4].takeIf { it >= 0 }, e[k + 5] == 1)
            }
            return Tree(nodes, edges, branches, out.width)
        }

        /**
         * Newest first, but every commit after all its loaded children (GitHub's dates can run
         * backwards across a rebase). As `core/src/github.rs` `date_order`, which the phone's own GitHub reads use.
         */
        fun order(commits: List<Commit>): List<Commit> {
            val index = commits.withIndex().associate { (i, c) -> c.id to i }
            val children = IntArray(commits.size)
            for (c in commits) for (p in c.parents) index[p]?.let { children[it]++ }
            val ready = java.util.PriorityQueue<Int>(
                compareByDescending<Int> { commits[it].time }.thenBy { it },
            )
            children.withIndex().filter { it.value == 0 }.forEach { ready += it.index }
            val out = ArrayList<Commit>(commits.size)
            while (ready.isNotEmpty()) {
                val i = ready.poll()
                out += commits[i]
                for (p in commits[i].parents) {
                    val j = index[p] ?: continue
                    if (--children[j] == 0) ready += j
                }
            }
            return out
        }
    }
}

/** A repo's tree, from what the snapshot holds. */
fun Repo.tree(): Tree {
    val tips = mutableMapOf<String, MutableList<String>>()
    for (b in branches) if (b.tip.isNotEmpty()) tips.getOrPut(b.tip) { mutableListOf() } += b.name
    if (defaultTip.isNotEmpty()) tips.getOrPut(defaultTip) { mutableListOf() }.add(0, defaultBranch)
    val prs = openPrs.filter { !it.fork }.associateBy { it.headBranch }
    return Tree.layout(commits, tips, defaultBranch, defaultTip.ifEmpty { null }, prs)
}
