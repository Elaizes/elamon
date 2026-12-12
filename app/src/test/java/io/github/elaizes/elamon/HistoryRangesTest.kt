package io.github.elaizes.elamon

import java.io.File
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import kotlinx.serialization.json.longOrNull
import io.github.elaizes.elamon.data.ProtocolJson
import io.github.elaizes.elamon.data.UiDoc
import io.github.elaizes.elamon.data.withoutRanges
import io.github.elaizes.elamon.ui.overRange

/** The chips over a graph or a timeline: its own range, live, and the long ones its `ranges` offer. */
class HistoryRangesTest {
	private val six = listOf("1h", "24h", "7d", "30d", "1y", "all")
	private val minute = 60_000L
	private val hour = 60 * minute
	private val day = 24 * hour
	private val dir = File(System.getProperty("elamon.fixtures") ?: error("elamon.fixtures isn't set; run the tests through Gradle"))

	private fun fixture(name: String): JsonObject = Json.parseToJsonElement(File(dir, "$name.json").readText()).jsonObject

	/** A chip as range-names.json writes it: a range by its name, '' for the widget's own. */
	private fun List<RangeChip>.names() = map { it.range?.key ?: "" }

	/** The unit of a range as range-names.json's `says` has it. */
	private val RangeUnit.letter get() = when (this) {
		RangeUnit.Hours -> "h"
		RangeUnit.Days -> "d"
		RangeUnit.Years -> "y"
		RangeUnit.All -> "all"
	}

	@Test
	fun theSixAsTheyWere() {
		assertEquals(listOf(hour, day, 7 * day, 30 * day, 365 * day, null), six.map { HistoryRange.of(it)?.ms })
		assertEquals(HistoryRange.ALL, HistoryRange.of("all"))
		// Not one of the six, yet a name all the same.
		assertEquals(90 * day, HistoryRange.of("90d")?.ms)
		assertNull(HistoryRange.of("90m"))
	}

	/** elamond/fixtures/range-names.json: what is a name and what it says, as the service and the page read it. */
	@Test
	fun namesAsTheFixtureHasThem() {
		val fx = fixture("range-names")
		val names = fx.getValue("names").jsonArray.map { it.jsonObject }
		assertTrue(names.isNotEmpty())
		for (case in names) {
			val name = case.getValue("name").jsonPrimitive.content
			val range = HistoryRange.of(name) ?: error("$name is a name")
			assertEquals(name, range.key)
			assertEquals(case.getValue("seconds").jsonPrimitive.longOrNull?.times(1000), range.ms, name)
			val says = case.getValue("says").jsonArray
			assertEquals(says[0].jsonPrimitive.content, range.unit.letter, name)
			assertEquals(says[1].jsonPrimitive.intOrNull, range.count.takeIf { range.unit != RangeUnit.All }, name)
		}
		val least = fx.getValue("least_seconds").jsonPrimitive.long
		val most = fx.getValue("most_seconds").jsonPrimitive.long
		assertEquals(least * 1000, names.mapNotNull { HistoryRange.of(it.getValue("name").jsonPrimitive.content)?.ms }.min())
		assertEquals(most * 1000, names.mapNotNull { HistoryRange.of(it.getValue("name").jsonPrimitive.content)?.ms }.max())
		val not = fx.getValue("not_names").jsonArray.map { it.jsonPrimitive.content }
		assertTrue(not.isNotEmpty())
		for (name in not) assertNull(HistoryRange.of(name), "${name.toList()} is no name")
	}

	@Test
	fun theFixturesChipsInOrder() {
		val cases = fixture("range-names").getValue("chips").jsonArray.map { it.jsonObject }
		assertTrue(cases.isNotEmpty())
		for (case in cases) {
			val own = case.getValue("own_seconds").jsonPrimitive.long * 1000
			val ranges = case.getValue("ranges").jsonArray.map { it.jsonPrimitive.content }
			val want = case.getValue("chips").jsonArray.map { it.jsonPrimitive.content }
			assertEquals(want, rangeChips(own, ranges).names(), case.toString())
		}
	}

	@Test
	fun aGraphsOwnRangeComesFirstThenTheLongOnes() {
		val chips = rangeChips(10 * minute, six)
		assertEquals(listOf("") + six, chips.names())
		assertEquals(10 * minute, chips.first().ms)
	}

	@Test
	fun shortestFirstLeavingOutOneAsLongAsItsOwn() {
		// A timeline of a day: its own is the day, live, between the hour and the week.
		assertEquals(listOf("1h", "", "7d", "30d", "1y", "all"), rangeChips(day, six).names())
		// Names this app can't read are left out, and twice the same is once.
		assertEquals(listOf("", "7d"), rangeChips(10 * minute, listOf("7d", "90m", "7d")).names())
	}

	@Test
	fun noChipsWithoutLongRanges() {
		// A service before 0.7 (no `ranges`), `ranges = false` (none), a small graph.
		assertEquals(emptyList(), rangeChips(10 * minute, null))
		assertEquals(emptyList(), rangeChips(10 * minute, emptyList()))
		// Nothing but one as long as its own: its own alone needs no chips.
		assertEquals(emptyList(), rangeChips(day, listOf("24h")))
		assertEquals(emptyList(), rangeChips(10 * minute, listOf("90m")))
	}

	@Test
	fun theUisChips() {
		val ui = ProtocolJson.decodeFromString(UiDoc.serializer(), File(dir, "0.7/ui-ups.json").readText())
		val widgets = ui.dashboard("ups.eco")!!.widgets
		val watts = widgets.first { it.id == "ups.eco/watts" }
		assertEquals(7, rangeChips(watts.range!! * 1000L, watts.ranges).size)
		val power = widgets.first { it.id == "ups.eco/power" }
		assertEquals(6, rangeChips(power.range!! * 1000L, power.ranges).size)
		// A 0.6.2 service's graphs, which have no `ranges`, have none.
		val old = ProtocolJson.decodeFromJsonElement(UiDoc.serializer(), withoutRanges(ProtocolJson.parseToJsonElement(File(dir, "ui.json").readText())))
		assertTrue(old.dashboards.flatMap { allWidgets(it.widgets) }.filter { it.type == "graph" }.all { rangeChips((it.range ?: 600) * 1000L, it.ranges).isEmpty() })
	}

	/** elamond/fixtures/0.11.6/ui-ranges.json: the ranges `[history] ranges` names, as its .toml says an app shows them. */
	@Test
	fun theRangesTheSettingsName() {
		val ui = ProtocolJson.decodeFromString(UiDoc.serializer(), File(dir, "0.11.6/ui-ranges.json").readText())
		val widgets = allWidgets(ui.dashboard("power")!!.widgets).associateBy { it.id }
		fun chips(id: String) = widgets.getValue(id).let { rangeChips(it.range!! * 1000L, it.ranges) }
		// The graph's own 10 minutes first, then every one named.
		assertEquals(listOf("", "1h", "12h", "24h", "36h", "48h", "7d", "30d", "1y", "all"), chips("power/watts").names())
		// The timeline of a day: its own in the place of 24 h.
		assertEquals(listOf("1h", "12h", "", "36h", "48h", "7d", "30d", "1y", "all"), chips("power/power").names())
		assertEquals(day, chips("power/power")[2].ms)
		// The small graph and the two with `ranges = false` have none.
		for (id in listOf("power/tile", "power/live", "power/day")) assertEquals(emptyList(), chips(id), id)
	}

	@Test
	fun spansAsAChipSaysThem() {
		assertEquals(SpanUnit.Seconds to 30L, spanParts(30_000))
		assertEquals(SpanUnit.Minutes to 10L, spanParts(10 * minute))
		assertEquals(SpanUnit.Minutes to 59L, spanParts(59 * minute))
		assertEquals(SpanUnit.Hours to 1L, spanParts(hour))
		assertEquals(SpanUnit.Hours to 24L, spanParts(day))
		assertEquals(SpanUnit.Hours to 47L, spanParts(47 * hour))
		assertEquals(SpanUnit.Days to 7L, spanParts(7 * day))
		assertEquals(SpanUnit.Days to 30L, spanParts(30 * day))
		// Rounded: 90 minutes read as 2 h.
		assertEquals(SpanUnit.Hours to 2L, spanParts(90 * minute))
	}

	@Test
	fun aScreenReaderHearsAllWithoutLast() {
		// "Last 10 min: …" live, "Last 7 days: …", but "All: …" rather than "Last All: …" (A172).
		assertEquals(R.string.a11y_chart, overRange(null))
		assertEquals(R.string.a11y_chart, overRange(HistoryRange.of("7d")))
		assertEquals(R.string.a11y_chart_all, overRange(HistoryRange.ALL))
	}
}
