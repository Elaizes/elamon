package io.github.elaizes.elamon

import kotlin.math.max
import kotlin.math.min
import io.github.elaizes.elamon.data.DEFAULT_HISTORY_SECONDS
import io.github.elaizes.elamon.data.DEFAULT_INTERVAL_MS
import io.github.elaizes.elamon.data.DataLine
import io.github.elaizes.elamon.data.HistoryEntry
import io.github.elaizes.elamon.data.UiDoc
import io.github.elaizes.elamon.data.Widget

/** Points of one series, oldest first: [t] on the service's clock in milliseconds, [v] NaN where a value was missing. */
interface Points {
	val size: Int
	fun t(i: Int): Long
	fun v(i: Int): Float

	/** How much time a chart of it spans, ending at its newest point. */
	val windowMs: Long

	/** A step longer than this is a gap (the screen was off, the computer asleep): no line across it. */
	val gapMs: Long

	/** The step before point [i] longer than this is a gap: by the steps around it where they are known. */
	fun gapMs(i: Int): Long = gapMs
}

fun Points.lastTime(): Long = if (size == 0) Long.MIN_VALUE else t(size - 1)


/**
 * A graph's (or a spark's) [seriesCount] series by the service's clock: primitive ring buffers,
 * grown on demand up to [MAX_POINTS], so a data line adds one point instead of copying every
 * series. The service's history replaces it; each data line's values are appended at its time, and
 * what falls out of [windowMs] (the graph's range) is dropped. [version] counts changes, for the
 * screen state that has to tell a redraw apart. Main thread only.
 */
class Hist(val seriesCount: Int, windowMs: Long = DEFAULT_HISTORY_SECONDS * 1000L) {
	var windowMs: Long = windowMs.coerceAtLeast(MIN_WINDOW_MS)
		set(value) {
			val w = value.coerceAtLeast(MIN_WINDOW_MS)
			if (w == field) return
			field = w
			prune()
			version++
		}

	/** How often points come now; gaps are measured against this as well as the median step. */
	var stepHintMs: Long = DEFAULT_INTERVAL_MS.toLong()

	var version = 0L
		private set

	var size = 0
		private set

	private var capacity = INITIAL_CAPACITY
	private var start = 0
	private var times = LongArray(capacity)
	private var columns = Array(seriesCount) { FloatArray(capacity) }

	private var medianVersion = -1L
	private var median = 0L

	val lastTime: Long get() = if (size == 0) Long.MIN_VALUE else t(size - 1)

	private fun slot(i: Int): Int = (start + i) % capacity

	fun t(i: Int): Long = times[slot(i)]

	/** The series [k], read when drawn; a new view each time, so a chart never skips a change. */
	fun points(k: Int): Points = Series(k)

	/** The usual time between points: what a gap is measured against. */
	fun medianStepMs(): Long {
		if (medianVersion != version) {
			median = if (size < 2) 0 else LongArray(size - 1) { t(it + 1) - t(it) }.apply { sort() }.let { it[it.size / 2] }
			medianVersion = version
		}
		return median
	}

	val gapMs: Long get() = GAP_FACTOR * max(medianStepMs(), stepHintMs)

	private var gapsVersion = -1L
	private var gapsHint = -1L
	private var gaps = LongArray(0)

	/**
	 * The step before point [i] longer than this is a gap: [GAP_FACTOR] times the usual step around it
	 * (the lower median of the [GAP_AROUND] steps on either side), never less than [stepHintMs]. The
	 * service's history has two steps (10 s further back, a tick near now): one bound for the whole
	 * chart broke the older part into dots, as the page's did before 0.11.4 (A137).
	 */
	fun gapMsAt(i: Int): Long {
		if (i <= 0 || i >= size) return Long.MAX_VALUE
		if (gapsVersion != version || gapsHint != stepHintMs) {
			val steps = LongArray(size - 1) { t(it + 1) - t(it) }
			gaps = LongArray(size)
			gaps[0] = Long.MAX_VALUE
			for (k in steps.indices) {
				val around = steps.copyOfRange(max(0, k - GAP_AROUND), min(steps.size, k + GAP_AROUND + 1)).apply { sort() }
				gaps[k + 1] = GAP_FACTOR * max(around[(around.size - 1) / 2], stepHintMs)
			}
			gapsVersion = version
			gapsHint = stepHintMs
		}
		return gaps[i]
	}

	fun clear() {
		size = 0
		start = 0
		version++
	}

	/** The service's record replaces the app's: it also covers the time nobody was watching. */
	fun replace(h: HistoryEntry) {
		size = 0
		start = 0
		for (i in h.t.indices) {
			if (size > 0 && h.t[i] <= lastTime) continue
			val s = push(h.t[i])
			for (k in 0 until seriesCount) columns[k][s] = point(h.v.getOrNull(k)?.getOrNull(i))
		}
		prune()
		version++
	}

	/** Adds [values] at [t], newer than the last point; false for a time already there. */
	fun append(t: Long, values: List<Double?>): Boolean {
		if (size > 0 && t <= lastTime) {
			// A clock turned back by more than the whole window starts over; a repeat is skipped.
			if (t >= lastTime - windowMs) return false
			clear()
		}
		val s = push(t)
		for (k in 0 until seriesCount) columns[k][s] = point(values.getOrNull(k))
		prune()
		version++
		return true
	}

	/**
	 * Adds [values] at [t] only once [stepMs] has passed since the newest point: a stream's points
	 * joining a long range's buckets, one to a bucket. False when it doesn't.
	 */
	fun appendEvery(t: Long, values: List<Double?>, stepMs: Long): Boolean {
		if (size > 0 && t - lastTime < stepMs) return false
		return append(t, values)
	}

	/**
	 * A data line's points: its [history] when it has one (the first of a dashboard), and its own
	 * [values] at [t] where that doesn't reach so far, so the newest point is never left out.
	 */
	fun take(t: Long, values: List<Double?>, history: HistoryEntry?) {
		if (history == null) {
			append(t, values)
			return
		}
		replace(history)
		if (t > lastTime) append(t, values)
	}

	/** A value as a point: NaN where it is missing, or past what a Float holds (no chart scales to it). */
	private fun point(v: Double?): Float = v?.toFloat()?.takeIf { it.isFinite() } ?: Float.NaN

	/** Room for one more point at the end, its time set and every value NaN; returns its slot. */
	private fun push(t: Long): Int {
		if (size == capacity) {
			if (capacity < MAX_POINTS) grow() else dropFirst()
		}
		val s = slot(size)
		times[s] = t
		size++
		for (c in columns) c[s] = Float.NaN
		return s
	}

	private fun grow() {
		val next = min(capacity * 2, MAX_POINTS)
		fun FloatArray.regrown() = FloatArray(next).also { out -> for (i in 0 until size) out[i] = this[slot(i)] }
		val t = LongArray(next).also { out -> for (i in 0 until size) out[i] = times[slot(i)] }
		columns = Array(seriesCount) { columns[it].regrown() }
		times = t
		start = 0
		capacity = next
	}

	private fun dropFirst() {
		start = (start + 1) % capacity
		size--
	}

	/** Drops what fell out of the window, keeping one point before it so a line still enters from the edge. */
	private fun prune() {
		val from = lastTime - windowMs
		while (size > 1 && t(1) <= from) dropFirst()
	}

	private inner class Series(private val k: Int) : Points {
		override val size: Int get() = this@Hist.size
		override fun t(i: Int): Long = this@Hist.t(i)
		override fun v(i: Int): Float = if (k < seriesCount) columns[k][slot(i)] else Float.NaN
		override val windowMs: Long get() = this@Hist.windowMs
		override val gapMs: Long get() = this@Hist.gapMs
		override fun gapMs(i: Int): Long = this@Hist.gapMsAt(i)
	}

	companion object {
		/** Only a memory guard: two hours at a point a second. The window decides what stays. */
		const val MAX_POINTS = 7200
		const val GAP_FACTOR = 3L
		/** The usual step around a point is the median of this many steps on either side. */
		const val GAP_AROUND = 5
		private const val MIN_WINDOW_MS = 10_000L
		private const val INITIAL_CAPACITY = 64
	}
}

/**
 * The points of the graphs and sparks of [line]'s dashboard in [ui], as a stream keeps them: each
 * one's [Hist] in [hists] (made, or made anew for another count of series), its window (a graph's
 * range, else as far back as the service keeps) and [stepMs], then the line's history and values
 * taken. [taken] is told each widget and the values it took, for what more the caller keeps of them.
 */
fun takeHists(hists: MutableMap<String, Hist>, ui: UiDoc, line: DataLine, stepMs: Long, taken: (Widget, List<Double?>) -> Unit = { _, _ -> }) {
	val dash = ui.dashboard(line.dashboard) ?: return
	for (w in allWidgets(dash.widgets)) {
		val graph = w.type == "graph"
		if (!graph && !(w.type == "value" && w.spark == true)) continue
		val count = if (graph) w.series?.size?.coerceAtLeast(1) ?: 1 else 1
		val window = ((if (graph) w.range else null)?.takeIf { it > 0 } ?: ui.service.historySeconds) * MS_PER_SECOND
		val h = hists[w.id]?.takeIf { it.seriesCount == count } ?: Hist(count, window).also { hists[w.id] = it }
		h.windowMs = window
		h.stepHintMs = stepMs
		val s = line.widgets[w.id]
		val values = if (graph) s?.numbers.orEmpty() else listOf(s?.number)
		h.take(line.t, values, line.history?.get(w.id))
		taken(w, values)
	}
}

private const val MS_PER_SECOND = 1000L
