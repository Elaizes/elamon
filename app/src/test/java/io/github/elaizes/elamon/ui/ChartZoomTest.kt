package io.github.elaizes.elamon.ui

import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.SaverScope
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

/** A chart's zoom kept across a turn of the phone and the list scrolled: no longer than the range it was for (A157). */
class ChartZoomTest {
	private val anything = SaverScope { true }

	private fun kept(z: KeptZoom): KeptZoom = keptZoomSaver.restore(with(keptZoomSaver) { anything.save(z) }!!)!!

	@Test
	fun aZoomKeptForAnotherRangeIsNone() {
		val state = mutableStateOf(KeptZoom("ups.rack/watts", "", Zoom.WHOLE))
		val live = ChartZoom(state, "ups.rack/watts", "")
		assertFalse(live.isZoomed)
		live.show(Zoom(0.25, 0.75))
		assertEquals(Zoom(0.25, 0.75), live.window)
		// The same kept state brought back for 7 days, or for another widget: not zoomed.
		assertEquals(Zoom.WHOLE, ChartZoom(state, "ups.rack/watts", "7d").window)
		assertEquals(Zoom.WHOLE, ChartZoom(state, "ups.rack/power", "").window)
		live.reset()
		assertFalse(live.isZoomed)
	}

	@Test
	fun keptAsItWas() {
		val z = KeptZoom("ups.rack/watts", "36h", Zoom(0.1, 0.35))
		assertEquals(z, kept(z))
		assertEquals(KeptZoom("w", "", Zoom.WHOLE), kept(KeptZoom("w", "", Zoom.WHOLE)))
		// What is no window is brought back as none.
		for (bad in listOf(Zoom(0.5, 0.5), Zoom(0.6, 0.4), Zoom(-0.1, 0.5), Zoom(0.5, 1.1), Zoom(Double.NaN, 0.5))) {
			assertEquals(Zoom.WHOLE, kept(KeptZoom("w", "", bad)).window, bad.toString())
		}
		assertTrue(kept(z).window.isZoomed)
	}
}
