package gitstat.core

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import java.io.File
import kotlin.test.Test
import kotlin.test.assertEquals

/** The shared spec's status cases (`spec/status/labels.json`): a clone's text and sync, word for word the PC's. */
class SpecStatusTest {
    private val file = generateSequence(File("").absoluteFile) { it.parentFile }
        .map { File(it, "spec/status/labels.json") }
        .first { it.isFile }

    @Test
    fun labelsEverySharedCaseAsThePcDoes() {
        val failed = Json.parseToJsonElement(file.readText()).jsonArray.mapNotNull { c ->
            val case = c.jsonObject
            val s = case["status"]!!.jsonObject
            fun n(k: String) = s[k]!!.jsonPrimitive.int
            fun text(k: String) = s[k]!!.jsonPrimitive.contentOrNull
            val status = LocalStatus(
                path = "/r",
                name = "r",
                ahead = n("ahead"),
                behind = n("behind"),
                dirty = s["dirty"]!!.jsonPrimitive.boolean,
                hasUpstream = s["has_upstream"]!!.jsonPrimitive.boolean,
                error = text("error"),
                fetchFailed = s["fetch_failed"]!!.jsonPrimitive.boolean,
                operation = text("operation"),
                detached = text("detached"),
                unpushed = s["unpushed"]!!.jsonArray.map { it.jsonArray[0].jsonPrimitive.content },
                stashes = n("stashes"),
            )
            val want = case["expect"]!!.jsonObject
            val label = want["label"]!!.jsonPrimitive.content
            val synced = want["synced"]!!.jsonPrimitive.boolean
            val tone = want["tone"]!!.jsonPrimitive.content
            val got = status.tone.name.lowercase()
            if (status.label == label && status.synced == synced && got == tone) null
            else "${case["about"]}: want '$label' $synced $tone, got '${status.label}' ${status.synced} $got"
        }
        assertEquals(emptyList(), failed, failed.joinToString("\n"))
    }
}
