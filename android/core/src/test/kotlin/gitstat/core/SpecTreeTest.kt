package gitstat.core

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import java.io.File
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

/**
 * The shared spec's tree cases (`spec/tree` at the repo's root): the phone lays each out
 * exactly as the PC's `src/graph.rs`, whose layout wrote each case's `expect`.
 */
class SpecTreeTest {
    private val dir = generateSequence(File("").absoluteFile) { it.parentFile }
        .map { File(it, "spec/tree") }
        .first { it.isDirectory }

    @Test
    fun laysOutEverySharedCaseAsThePcDoes() {
        val cases = dir.listFiles { f -> f.extension == "json" }!!.sortedBy { it.name }
        assertTrue(cases.isNotEmpty())
        val failed = cases.mapNotNull { f ->
            val case = Json.parseToJsonElement(f.readText()).jsonObject
            val got = layout(case)
            if (got == case["expect"]) null else "${f.name}:\n  want ${case["expect"]}\n  got  $got"
        }
        assertEquals(emptyList(), failed, failed.joinToString("\n"))
    }

    private fun layout(case: JsonObject): JsonElement {
        val default = case["default_branch"]!!.jsonPrimitive.content
        val branches = case["branches"]!!.jsonObject.mapValues { it.value.jsonPrimitive.content }
        val tip = branches.getValue(default)
        // The default branch first, then the rest by name, as the PC's refs come.
        val tips = mutableMapOf<String, MutableList<String>>()
        tips.getOrPut(tip) { mutableListOf() } += default
        for ((name, id) in branches.toSortedMap()) if (name != default) tips.getOrPut(id) { mutableListOf() } += name
        val commits = case["commits"]!!.jsonArray.map { c ->
            val o = c.jsonObject
            Commit(o["id"]!!.jsonPrimitive.content, o["parents"]!!.jsonArray.map { it.jsonPrimitive.content }, 0, "")
        }
        val t = Tree.layout(commits, tips, default, tip)
        return buildJsonObject {
            put("width", t.width)
            put("nodes", JsonArray(t.nodes.map { n ->
                buildJsonObject {
                    put("lane", n.lane)
                    put("class", n.ink.name.lowercase())
                    put("branch", n.branch?.let { JsonPrimitive(t.branches[it]) } ?: JsonNull)
                    put("merge", n.merge)
                }
            }))
            put("edges", JsonArray(t.edges.map { e ->
                buildJsonObject {
                    put("child", JsonArray(listOf(JsonPrimitive(e.childRow), JsonPrimitive(e.childLane))))
                    put("via", e.via)
                    put("parent", if (e.parentRow == null) JsonNull else JsonArray(listOf(JsonPrimitive(e.parentRow), JsonPrimitive(e.parentLane))))
                    put("first", e.first)
                }
            }))
        }
    }
}
