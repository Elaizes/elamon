package io.github.elaizes.elamon.ui

import kotlin.math.abs
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.double
import kotlinx.serialization.json.float
import kotlinx.serialization.json.floatOrNull
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import io.github.elaizes.elamon.Points
import io.github.elaizes.elamon.lastTime

class ChartMathTest {
	private class Fixed(private val times: LongArray, override val windowMs: Long = 600_000, override val gapMs: Long = 3000) : Points {
		override val size get() = times.size
		override fun t(i: Int) = times[i]
		override fun v(i: Int) = i.toFloat()
	}

	@Test
	fun xFollowsTime() {
		val w = 600f
		assertEquals(600f, chartX(1_000_000, 1_000_000, 600_000, w))
		assertEquals(0f, chartX(400_000, 1_000_000, 600_000, w))
		assertEquals(300f, chartX(700_000, 1_000_000, 600_000, w))
		// Older than the window: left of the chart, clipped there.
		assertTrue(chartX(300_000, 1_000_000, 600_000, w) < 0f)
		assertEquals(700_000L, timeAtX(300f, 1_000_000, 600_000, w))
		assertEquals(1_000_000L, timeAtX(600f, 1_000_000, 600_000, w))
	}

	@Test
	fun nearestPointByTime() {
		val p = Fixed(longArrayOf(1000, 2000, 5000, 6000))
		assertEquals(0, nearestIndex(p, 0))
		assertEquals(0, nearestIndex(p, 1400))
		assertEquals(1, nearestIndex(p, 1600))
		assertEquals(1, nearestIndex(p, 3400))
		assertEquals(2, nearestIndex(p, 3600))
		assertEquals(3, nearestIndex(p, 99_000))
		assertEquals(-1, nearestIndex(Fixed(longArrayOf()), 5))
		assertEquals(6000L, p.lastTime())
		assertEquals(Long.MIN_VALUE, Fixed(longArrayOf()).lastTime())
	}

	@Test
	fun firstVisibleStartsJustBeforeTheWindow() {
		val p = Fixed(longArrayOf(1000, 2000, 3000, 4000))
		assertEquals(1, firstVisibleIndex(p, 2500))
		assertEquals(1, firstVisibleIndex(p, 2000))
		assertEquals(0, firstVisibleIndex(p, 500))
		assertEquals(3, firstVisibleIndex(p, 9000))
	}

	@Test
	fun gaps() {
		assertFalse(isGap(1000, 4000, 3000))
		assertTrue(isGap(1000, 4001, 3000))
	}

	@Test
	fun tooltipStaysInside() {
		assertEquals(250f, tooltipLeft(300f, 100f, 600f))
		assertEquals(0f, tooltipLeft(10f, 100f, 600f))
		assertEquals(500f, tooltipLeft(590f, 100f, 600f))
		// Wider than the chart, as at a large font: it starts at the left edge instead of throwing.
		assertEquals(0f, tooltipLeft(100f, 800f, 600f))
		assertEquals(0f, tooltipLeft(0f, 0f, 0f))
	}

	@Test
	fun scales() {
		// Fixed, as for percentages.
		assertEquals(100f, chartScale(130f, 100f, 1f, binary = false))
		// The data with headroom, rounded: 80 °C wants 92, which reads as 100.
		assertEquals(100f, chartScale(80f, null, 60f, binary = false))
		assertEquals(50f, chartScale(30f, null, 50f, binary = false))
		assertEquals(2048f, chartScale(1000f, null, 64f, binary = true))
		// Unrounded: the floor unless the data runs higher, then the data itself.
		assertEquals(100f, chartScale(80f, null, 100f, binary = false, round = false))
		assertEquals(110f * Thresholds.CHART_HEADROOM, chartScale(110f, null, 100f, binary = false, round = false))
	}

	@Test(timeout = 1000)
	fun scalesPastWhatAFloatHoldsEnd() {
		// A JSON number over 3.4e38 is infinite as a Float: rounding it used to go round for ever.
		assertEquals(Float.MAX_VALUE, niceCeiling(Float.POSITIVE_INFINITY))
		assertEquals(Float.MAX_VALUE, niceBinary(Float.POSITIVE_INFINITY))
		assertEquals(1f, niceCeiling(Float.NaN))
		assertEquals(1f, niceCeiling(Float.NEGATIVE_INFINITY))
		// Near the top, a round number would be past it.
		assertTrue(niceCeiling(3e38f).isFinite())
		assertTrue(niceBinary(3e38f).isFinite())
		assertEquals(Float.MIN_VALUE, niceCeiling(Float.MIN_VALUE))
		// The data, the floor or the fixed top past a Float: the chart still gets a number it can divide by.
		assertEquals(Float.MAX_VALUE, chartScale(Float.POSITIVE_INFINITY, null, 1f, binary = false))
		assertEquals(Float.MAX_VALUE, chartScale(10f, null, Float.POSITIVE_INFINITY, binary = false))
		assertEquals(Float.MAX_VALUE, chartScale(10f, null, Float.POSITIVE_INFINITY, binary = true))
		assertEquals(Float.MAX_VALUE, chartScale(10f, null, Float.POSITIVE_INFINITY, binary = false, round = false))
		assertEquals(20f, chartScale(10f, Float.POSITIVE_INFINITY, 1f, binary = false))
		assertEquals(20f, chartScale(10f, 0f, 1f, binary = false))
		assertEquals(1f, chartScale(0f, null, 0f, binary = false, round = false))
	}

	private class Values(private val times: LongArray, private val values: FloatArray) : Points {
		override val size get() = times.size
		override val windowMs = 600_000L
		override val gapMs = 3000L
		override fun t(i: Int) = times[i]
		override fun v(i: Int) = values[i]
	}

	@Test
	fun latestAndPeak() {
		val p = Values(longArrayOf(1000, 2000, 3000, 4000), floatArrayOf(90f, 20f, 50f, Float.NaN))
		assertEquals(50f, p.latest())
		assertEquals(90f, p.peak(0))
		// From 2500 on, with the point just before it that the line enters by.
		assertEquals(50f, p.peak(2500))
		assertTrue(Values(longArrayOf(1000), floatArrayOf(Float.NaN)).latest().isNaN())
		assertTrue(Values(longArrayOf(), floatArrayOf()).peak(0).isNaN())
	}

	/** elamond/fixtures/chart-range.json: a chart's bottom and top, as the page has them (A142, G181). */
	@Test
	fun aChartFromItsBottomToItsTopAsThePageHasIt() {
		val fixtures = java.io.File(System.getProperty("elamon.fixtures") ?: error("elamon.fixtures isn't set; run the tests through Gradle"))
		val cases = kotlinx.serialization.json.Json.parseToJsonElement(java.io.File(fixtures, "chart-range.json").readText()).jsonArray
		assertTrue(cases.isNotEmpty())
		for (c in cases) {
			val o = c.jsonObject
			val num = { k: String -> o.getValue(k).jsonPrimitive.floatOrNull }
			val data = o.getValue("data").jsonArray.map { it.jsonPrimitive.float }
			val want = o.getValue("range").jsonArray.map { it.jsonPrimitive.float }
			val r = chartRange(data[0], data[1], num("min"), num("max"), num("floor")!!, o.getValue("binary").jsonPrimitive.boolean)
			assertEquals(want, listOf(r.bottom, r.top), o.toString())
		}
		assertEquals(0f, ChartRange(-20f, 20f).y(20f, 100f))
		assertEquals(50f, ChartRange(-20f, 20f).y(0f, 100f))
	}

	@Test
	fun lastVisibleEndsJustAfterTheWindow() {
		val p = Fixed(longArrayOf(1000, 2000, 3000, 4000))
		assertEquals(2, lastVisibleIndex(p, 2500))
		assertEquals(1, lastVisibleIndex(p, 2000))
		assertEquals(0, lastVisibleIndex(p, 500))
		assertEquals(3, lastVisibleIndex(p, 9000))
		assertEquals(-1, lastVisibleIndex(Fixed(longArrayOf()), 9000))
	}

	private fun zoomFixture() = kotlinx.serialization.json.Json.parseToJsonElement(
		java.io.File(System.getProperty("elamon.fixtures") ?: error("elamon.fixtures isn't set; run the tests through Gradle"), "zoom.json").readText(),
	).jsonObject

	private fun kotlinx.serialization.json.JsonElement.zoom() = jsonArray.let { Zoom(it[0].jsonPrimitive.double, it[1].jsonPrimitive.double) }

	private fun assertNear(want: Zoom, got: Zoom, case: String) {
		assertTrue(abs(want.start - got.start) <= 1e-9 && abs(want.end - got.end) <= 1e-9, "$case: $got")
	}

	/** elamond/fixtures/zoom.json: a chart's zoom, as the page works it out. */
	@Test
	fun zoomAsThePageHasIt() {
		val fx = zoomFixture()
		assertEquals(Thresholds.ZOOM_LEAST, fx.getValue("least").jsonPrimitive.double)
		assertEquals(Thresholds.ZOOM_WHOLE, fx.getValue("whole").jsonPrimitive.double)
		val moved = fx.getValue("moved").jsonArray.map { it.jsonObject }
		val selected = fx.getValue("selected").jsonArray.map { it.jsonObject }
		val shown = fx.getValue("shown").jsonArray.map { it.jsonObject }
		val visible = fx.getValue("visible").jsonArray.map { it.jsonObject }
		assertTrue(moved.isNotEmpty() && selected.isNotEmpty() && shown.isNotEmpty() && visible.isNotEmpty())
		for (c in moved) {
			val num = { k: String -> c.getValue(k).jsonPrimitive.double }
			assertNear(c.getValue("gives").zoom(), c.getValue("window").zoom().moved(num("from"), num("to"), num("factor")), c.toString())
		}
		for (c in selected) {
			val num = { k: String -> c.getValue(k).jsonPrimitive.double }
			assertNear(c.getValue("gives").zoom(), c.getValue("window").zoom().selected(num("a"), num("b")), c.toString())
		}
		for (c in shown) {
			val num = { k: String -> c.getValue(k).jsonPrimitive.long }
			val want = c.getValue("gives").jsonArray.map { it.jsonPrimitive.long }
			assertEquals(want[0] to want[1], c.getValue("window").zoom().shown(num("start"), num("end")), c.toString())
		}
		for (c in visible) {
			val p = Fixed(c.getValue("times").jsonArray.map { it.jsonPrimitive.long }.toLongArray())
			val num = { k: String -> c.getValue(k).jsonPrimitive.long }
			assertEquals(c.getValue("first").jsonPrimitive.int, firstVisibleIndex(p, num("start")), c.toString())
			assertEquals(c.getValue("last").jsonPrimitive.int, lastVisibleIndex(p, num("end")), c.toString())
		}
	}

	@Test
	fun aZoomedChartReadsThePartShown() {
		val p = Values(longArrayOf(1000, 2000, 3000, 4000, 5000), floatArrayOf(90f, 20f, 50f, Float.NaN, 10f))
		// The newest and the peak from 2500 to 3500: the point past each edge counts, as the line crosses it.
		assertEquals(50f, p.latest(3500))
		assertEquals(50f, p.peak(2500, 3500))
		assertEquals(90f, p.peak(1500, 3500))
		// Not zoomed, as before.
		assertEquals(10f, p.latest())
		assertEquals(90f, p.peak(0))
		assertTrue(p.latest(500).isNaN())
		// A finger reads the points in the part shown, not the ones past its edges.
		assertEquals(1, nearestIndexIn(p, 1900, 1800, 3500))
		assertEquals(1, nearestIndexIn(p, 1100, 1800, 3500))
		assertEquals(2, nearestIndexIn(p, 3900, 1800, 3500))
		// None in it, the line only crossing: nothing to read, as on the page.
		assertEquals(-1, nearestIndexIn(p, 2300, 2200, 2400))
		assertEquals(-1, nearestIndexIn(p, 2700, 2200, 2800))
		// At an edge exactly, it is in.
		assertEquals(1, nearestIndexIn(p, 2300, 2000, 2400))
		assertEquals(2, nearestIndexIn(p, 2700, 2200, 3000))
		assertEquals(-1, nearestIndexIn(Values(longArrayOf(), floatArrayOf()), 5, 0, 9))
	}

	@Test
	fun theMomentsAZoomShows() {
		// Not zoomed: the range itself, to the millisecond.
		assertEquals(1_699_913_600_000L to 1_700_000_000_000L, Zoom.WHOLE.shown(1_699_913_600_000L, 1_700_000_000_000L))
		assertEquals(1_000L, Zoom(0.25, 0.75).firstShown(0, 4000))
		assertEquals(3_000L, Zoom(0.25, 0.75).lastShown(0, 4000))
		// A window that is no number shows the range's start, rather than throwing while a chart draws.
		assertEquals(1000L to 1000L, Zoom(Double.NaN, Double.NaN).shown(1000, 5000))
	}

	@Test
	fun zoomedOrNot() {
		assertFalse(Zoom.WHOLE.isZoomed)
		assertTrue(Zoom(0.0, 0.5).isZoomed)
		assertTrue(Zoom(0.5, 1.0).isZoomed)
		// Out as far as it goes, it isn't zoomed any more.
		assertEquals(Zoom.WHOLE, Zoom(0.25, 0.75).moved(0.5, 0.5, 0.5))
		// A double tap twice closer, the moment under it staying under it.
		assertNear(Zoom(0.05, 0.55), Zoom.WHOLE.moved(0.1, 0.1, Thresholds.ZOOM_DOUBLE_TAP), "a tap near the left edge")
	}

	/** What JSON can't hold: a pinch of two fingers in one place, a moment past the edges, a broken distance. */
	@Test
	fun zoomPastNumbersChangesNothing() {
		val z = Zoom(0.25, 0.75)
		for (bad in listOf(Double.NaN, Double.POSITIVE_INFINITY, Double.NEGATIVE_INFINITY)) {
			assertEquals(z, z.moved(bad, 0.5, 2.0), "from $bad")
			assertEquals(z, z.moved(0.5, bad, 2.0), "to $bad")
		}
		assertEquals(z, z.selected(Double.NaN, 0.5))
		assertEquals(z, z.selected(0.5, Double.NaN))
		// A selection past the edges ends at them.
		assertNear(z.selected(0.0, 0.5), z.selected(Double.NEGATIVE_INFINITY, 0.5), "from far left")
		assertNear(z.selected(0.5, 1.0), z.selected(0.5, Double.POSITIVE_INFINITY), "to far right")
		assertEquals(z, z.moved(0.5, 0.5, Double.NaN))
		assertEquals(z, z.moved(0.5, 0.5, Double.NEGATIVE_INFINITY))
		// Two fingers that started in one place and moved apart: infinitely closer is as close as it goes.
		assertNear(Zoom(0.49, 0.51), Zoom.WHOLE.moved(0.5, 0.5, Double.POSITIVE_INFINITY), "an infinite factor")
		assertTrue(Zoom.WHOLE.moved(0.5, 0.5, Double.POSITIVE_INFINITY).let { it.end - it.start >= Thresholds.ZOOM_LEAST - 1e-12 })
		// A range of nothing shows nothing; one the other way round, no less.
		assertEquals(0L to 0L, Zoom(0.3, 0.6).shown(0, 0))
		assertEquals(1000L to 1000L, Zoom.WHOLE.shown(1000, 1000))
	}
}
