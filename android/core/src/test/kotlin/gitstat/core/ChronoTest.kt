package gitstat.core

import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertTrue

class ChronoTest {
    private val cards = Cards(width = 240f, gap = 8f, plates = 6f, inset = 10f)
    private val slot = 250f

    @Test
    fun rulerTiers() {
        // 2025-12-02 12:00 UTC, an hour ahead locally.
        val t = 1_764_676_800.0
        val (fine, coarse) = tiers(Unit(Unit.Kind.DAYS, 1), t - 10 * 86_400.0, t, 3_600)
        assertEquals("23", fine[0].second)
        assertEquals("Dec 2025", coarse.last().second)
        val (_, hours) = tiers(Unit(Unit.Kind.HOURS, 3), t - 86_400.0, t, 3_600)
        assertEquals("Tue Dec 2, 2025", hours.last().second)
        assertEquals("Nov 28 – Dec 2, 2025", spanWords(t - 4 * 86_400.0, t, 3_600))
        assertEquals("week", Unit(Unit.Kind.DAYS, 7).words())
    }

    @Test
    fun cardsStackUntilTheyFitSideBySide() {
        val g = groups(listOf(0 to 600f, 1 to 560f, 2 to 500f, 3 to 100f), 640f, cards)
        assertEquals(2, g.size)
        assertEquals(listOf(0, 1, 2), g[0].rows)
        assertEquals(listOf(3), g[1].rows)
        assertTrue(g[0].left + cards.width <= 640f)
        assertTrue(g[1].left + cards.width + cards.gap <= g[0].left + 0.01f)
        assertEquals(3, groups(listOf(0 to 900f, 1 to 600f, 2 to 300f), 1000f, cards).size)
    }

    @Test
    fun slotsKeepTheirOwnCards() {
        val g = slotGroups(listOf(0 to 500f, 1 to 500f, 2 to 250f), 600f, cards)
        assertEquals(listOf(listOf(0, 1), listOf(2)), g.map { it.rows })
    }

    @Test
    fun zoomSettlesOnADayThenGoesOnPastIt() {
        val room = 300f
        val day = 86_400.0 / room
        assertEquals(day, snap(day / 1.5, day * 1.2, room))
        assertEquals(day, snap(day * 1.4, day * 1.1, room))
        assertEquals(day * 1.3, snap(day, day * 1.3, room))
        assertEquals(day * 2.6, snap(day * 2.0, day * 2.6, room))
        assertEquals(day, settle(day * 1.1, room))
        assertEquals(day * 2.0, settle(day * 2.0, room))
    }

    @Test
    fun civilRoundTrips() {
        for (days in listOf(-1000L, 0, 1, 59, 365, 10_957, 20_000, 20_789)) {
            val (y, m, d) = civil(days)
            assertEquals(days, daysFromCivil(y, m, d))
        }
        assertEquals(Triple(1970L, 1L, 1L), civil(0))
    }

    @Test
    fun slotsLayCommitsACardApart() {
        val noon = (daysFromCivil(2025, 12, 3) * 86_400 + 43_200).toDouble()
        val monday = (daysFromCivil(2025, 12, 1) * 86_400).toDouble()
        assertEquals(monday, Level.WEEK.start(noon, 0))
        assertEquals(noon - 1_800, Level.HOUR.start(noon + 1_800 - 1, 1_800))
        assertEquals("12:00", slotWords(Level.HOUR, noon, 0).first)
        assertEquals(Level.HOUR, Level.EACH.coarser())
        assertEquals(Level.EACH, Level.HOUR.finer())
        assertEquals(monday + 2 * 86_400.0 - 3_600.0, Level.DAY.start(noon, 3_600))
        var s = Scale(1.0, 0.0, 30.0, pad = 10f, slot = slot, slots = Slots(Level.EACH, listOf(10.0, 20.0, 30.0)))
        assertEquals(500f - slot / 2, s.x(500f, 30.0))
        assertEquals(500f - slot / 2 - slot, s.x(500f, 20.0))
        assertEquals(s.x(500f, 20.0), s.x(500f, 25.0))
        assertEquals(20.0, s.time(500f, s.x(500f, 20.0)))
        s = s.copy(was = Was(null, 0.0, 0.5f))
        assertEquals(0.5f, s.slotted())
    }

    @Test
    fun scaleMapsTimeBothWays() {
        val s = Scale(60.0, 30.0, 1_000_000.0, pad = 10f, slot = slot)
        val x = s.x(400f, 994_000.0)
        assertTrue(kotlin.math.abs(s.time(400f, x) - 994_000.0) < 1e-2)
        assertTrue(kotlin.math.abs(s.x(400f, 1_000_000.0) - (400f - 10f + 30f)) < 1e-3)
    }

    @Test
    fun unitsGrowWithZoom() {
        assertEquals(Unit(Unit.Kind.MINUTES, 1), Unit.of(1.0, 60f))
        assertEquals(Unit(Unit.Kind.HOURS, 1), Unit.of(60.0, 60f))
        assertEquals(Unit(Unit.Kind.MONTHS, 3), Unit.of(86_400.0, 60f))
    }

    @Test
    fun dayTicksLandOnLocalMidnight() {
        val t0 = daysFromCivil(2026, 12, 1) * 86_400
        val ticks = ticks(Unit(Unit.Kind.DAYS, 1), t0.toDouble(), (t0 + 2 * 86_400).toDouble(), 3_600)
        assertEquals(t0 + 86_400 - 3_600 to "Dec 2", ticks[0])
    }

    @Test
    fun monthTicksSayTheYearInJanuary() {
        val t0 = daysFromCivil(2025, 11, 15) * 86_400
        val t1 = daysFromCivil(2026, 2, 15) * 86_400
        val labels = ticks(Unit(Unit.Kind.MONTHS, 1), t0.toDouble(), t1.toDouble(), 0).map { it.second }
        assertEquals(listOf("Dec", "2026", "Feb"), labels)
    }

    @Test
    fun sameSecondCommitsShareIt() {
        val c = listOf(
            Commit("a", listOf("b"), 100, "a"),
            Commit("b", listOf("c"), 100, "b"),
            Commit("c", emptyList(), 90, "c"),
        )
        assertEquals(100.5, moment(c, 0))
        assertEquals(100.0, moment(c, 1))
        assertEquals(90.0, moment(c, 2))
    }
}
