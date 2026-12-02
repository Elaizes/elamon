package io.github.elaizes.elamon.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.Stable
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.pointer.PointerEventPass
import androidx.compose.ui.input.pointer.PointerId
import androidx.compose.ui.input.pointer.PointerInputChange
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.Dp
import io.github.elaizes.elamon.R

/**
 * A graph's or a timeline's zoom while it is on screen: its [window] over the range it shows. Kept
 * across a turn of the phone and the list scrolled away and back, never longer: with whose it is,
 * the widget and its range, as what is brought back isn't checked against what asked for it (A157).
 * One kept for another range than the one shown is no zoom.
 */
@Stable
class ChartZoom internal constructor(private val kept: MutableState<KeptZoom>, private val widget: String, private val range: String) {
	/** The part of the range shown; all of it when what is kept was another range's. */
	val window: Zoom get() = kept.value.takeIf { it.widget == widget && it.range == range }?.window ?: Zoom.WHOLE

	val isZoomed: Boolean get() = window.isZoomed

	fun show(window: Zoom) {
		kept.value = KeptZoom(widget, range, window)
	}

	fun reset() = show(Zoom.WHOLE)
}

/** A zoom as it is kept: the widget's id, the range it showed (its name, "" for its own) and the window. */
internal data class KeptZoom(val widget: String, val range: String, val window: Zoom)

internal val keptZoomSaver = listSaver<KeptZoom, Any>(
	save = { listOf(it.widget, it.range, it.window.start, it.window.end) },
	restore = { saved ->
		val start = saved[2] as Double
		val end = saved[3] as Double
		// A window that isn't one is no zoom.
		val window = if (start >= 0.0 && start < end && end <= 1.0) Zoom(start, end) else Zoom.WHOLE
		KeptZoom(saved[0] as String, saved[1] as String, window)
	},
)

/** The zoom of [widget] over the range named [range] ("" for its own, live), all of it to begin with. */
@Composable
fun rememberChartZoom(widget: String, range: String): ChartZoom {
	val kept = rememberSaveable(widget, range, stateSaver = keptZoomSaver) { mutableStateOf(KeptZoom(widget, range, Zoom.WHOLE)) }
	return remember(kept, widget, range) { ChartZoom(kept, widget, range) }
}

/** How far apart two taps of a double tap may fall, the phone's own. */
@Composable
fun doubleTapSlop(): Float {
	val context = LocalContext.current
	return remember(context) { android.view.ViewConfiguration.get(context).scaledDoubleTapSlop.toFloat() }
}

/** Two fingers since they were put down: which, the window then, the point between them and how far apart they were. */
private class Pinch(val fingers: List<PointerId>, val window: Zoom, val x: Float, val spread: Float)

/**
 * Two fingers and a double tap on a chart or a timeline move its [zoom]. Two fingers pinched bring
 * it closer or further around the point between them, and moved together pan it, each step worked
 * out from where they were put down so it doesn't drift; a double tap brings it twice closer around
 * the tap. A place is a share of the width less [inset] on the right (a chart's room for its newest
 * point); two taps of a double tap are no further apart than [doubleTapSlop].
 *
 * One finger is left as it was, to read a value and to scroll the list: these are seen in the
 * Initial pass, before the chart's own handlers and the list's, and what is the zoom's alone is
 * consumed there, so that neither reads nor scrolls with it: every change from when two fingers are
 * down until all are up again. A first tap is left alone, so a press still reads at once; of the
 * second only the down and the up, so it reads nothing, however long it rests; once it moves (a
 * scroll begun right after a tap) it is no double tap and is left alone too.
 */
fun Modifier.zoomGestures(zoom: ChartZoom, inset: Dp, doubleTapSlop: Float): Modifier = pointerInput(zoom, inset, doubleTapSlop) {
	// The last single tap's end, for a double tap: where and when.
	var tapAt: Offset? = null
	var tapUp = 0L
	fun share(x: Float): Double = x.toDouble() / (size.width - inset.toPx())
	awaitEachGesture {
		val down = awaitFirstDown(requireUnconsumed = false, pass = PointerEventPass.Initial)
		val before = tapAt
		tapAt = null
		val after = down.uptimeMillis - tapUp
		val second = before != null && after in viewConfiguration.doubleTapMinTimeMillis..viewConfiguration.doubleTapTimeoutMillis &&
			(down.position - before).getDistance() <= doubleTapSlop
		if (second) down.consume()
		var pinch: Pinch? = null
		var tap = true
		var last: PointerInputChange = down
		do {
			val event = awaitPointerEvent(PointerEventPass.Initial)
			val pressed = event.changes.filter { it.pressed }
			if (pressed.size >= 2) {
				tap = false
				val fingers = pressed.map { it.id }
				val centre = pressed.fold(Offset.Zero) { sum, c -> sum + c.position } / pressed.size.toFloat()
				val spread = pressed.sumOf { (it.position - centre).getDistance().toDouble() }.toFloat() / pressed.size
				val p = pinch
				// Another finger down or up starts over from the window as it is.
				if (p == null || p.fingers != fingers) {
					pinch = Pinch(fingers, zoom.window, centre.x, spread)
				} else if (p.spread > 0f) {
					zoom.show(p.window.moved(share(p.x), share(centre.x), (spread / p.spread).toDouble()))
				}
			}
			event.changes.firstOrNull { it.id == down.id }?.let { last = it }
			if (pinch != null) {
				event.changes.forEach { it.consume() }
			} else if (tap) {
				val moved = (last.position - down.position).getDistance() > viewConfiguration.touchSlop
				// A first tap is short, or it was a press to read a value. The second may rest as long as it
				// likes: it reads nothing either way, and a slow hand still means the zoom.
				tap = !moved && (second || last.uptimeMillis - down.uptimeMillis < viewConfiguration.longPressTimeoutMillis)
				// The second tap's up: twice closer around where it fell.
				if (tap && second && pressed.isEmpty()) {
					val x = share(down.position.x)
					zoom.show(zoom.window.moved(x, x, Thresholds.ZOOM_DOUBLE_TAP))
					event.changes.forEach { it.consume() }
				}
			}
		} while (event.changes.any { it.pressed })
		// A tap, which a second may follow; the second ends a double tap.
		if (tap && pinch == null && !second) {
			tapAt = last.position
			tapUp = last.uptimeMillis
		}
	}
}

/**
 * "Reset zoom" over a corner of a chart while [zoom] shows a part of its range: a button of its
 * own, for TalkBack and a finger alike, the size of a chip. Laid over the chart, it moves nothing.
 */
@Composable
fun ResetZoom(zoom: ChartZoom, modifier: Modifier = Modifier) {
	if (!zoom.isZoomed) return
	Box(
		modifier
			.heightIn(min = Sizes.chip)
			.clip(PillShape)
			.background(MaterialTheme.colorScheme.secondaryContainer)
			.clickable(role = Role.Button) { zoom.reset() }
			.padding(horizontal = Space.m),
		contentAlignment = Alignment.Center,
	) {
		Text(stringResource(R.string.chart_reset_zoom), style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.onSecondaryContainer, maxLines = 1)
	}
}
