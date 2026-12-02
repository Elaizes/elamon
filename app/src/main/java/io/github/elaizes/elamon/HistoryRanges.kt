package io.github.elaizes.elamon

import kotlin.math.roundToLong

/** What a long range's name counts in: hours, days, years of 365 days, or all there is. */
enum class RangeUnit(val ms: Long?) {
	Hours(HOUR_MS),
	Days(DAY_MS),
	Years(YEAR_MS),
	All(null),
}

/**
 * A long range `GET /api/v1/history` answers, by the name a graph's or a timeline's `ranges` give it
 * (docs/protocol.md, "Range names"): [ms] back from now, null for all of it; [count] of [unit], as
 * its chip says it ("36 h", "2 days"), 0 for all of it. The service (history/range.rs) and the page
 * (history.js) read the names the same way: elamond/fixtures/range-names.json holds what all three
 * are tested on.
 */
data class HistoryRange(val key: String, val ms: Long?, val unit: RangeUnit, val count: Int) {
	companion object {
		val ALL = HistoryRange("all", null, RangeUnit.All, 0)

		/**
		 * A range by its name: `all`, or a whole number without a leading zero and `h`, `d` or `y`, an
		 * hour to ten years long. Null for anything else, a name this app can't read (a newer
		 * service's): its chip is left out. Digits are 0 to 9 alone, not every script's.
		 */
		fun of(key: String): HistoryRange? {
			if (key == ALL.key) return ALL
			if (key.length < 2 || key.length > MOST_DIGITS + 1) return null
			val unit = when (key.last()) {
				'h' -> RangeUnit.Hours
				'd' -> RangeUnit.Days
				'y' -> RangeUnit.Years
				else -> return null
			}
			val digits = key.dropLast(1)
			if (digits.first() == '0' || digits.any { it !in '0'..'9' }) return null
			val count = digits.toInt()
			val ms = count * (unit.ms ?: return null)
			if (ms !in LEAST_MS..MOST_MS) return null
			return HistoryRange(key, ms, unit, count)
		}
	}
}

/** One of the chips over a graph or a timeline: its own range, live ([range] null), or a long one; [ms] orders them. */
data class RangeChip(val range: HistoryRange?, val ms: Long)

/**
 * The chips of a graph or timeline whose own range is [liveMs] and which offers [ranges]: its own
 * and the long ones this app can read, shortest first; of two as long, the first named. One as
 * long as its own is left out. None where it offers none (a service before 0.7, a small graph), or
 * only its own would be left.
 */
fun rangeChips(liveMs: Long, ranges: List<String>?): List<RangeChip> {
	val long = ranges.orEmpty().mapNotNull(HistoryRange::of).distinctBy { it.ms }.filter { it.ms != liveMs }
	if (long.isEmpty()) return emptyList()
	return (long.map { RangeChip(it, it.ms ?: Long.MAX_VALUE) } + RangeChip(null, liveMs)).sortedBy { it.ms }
}

/** What a span is counted in, as a chip says it. */
enum class SpanUnit { Seconds, Minutes, Hours, Days }

/** A span as a chip says it: seconds under a minute, minutes under an hour, hours under two days, then days; rounded. */
fun spanParts(ms: Long): Pair<SpanUnit, Long> = when {
	ms < MINUTE_MS -> SpanUnit.Seconds to (ms / SECOND_MS.toDouble()).roundToLong()
	ms < HOUR_MS -> SpanUnit.Minutes to (ms / MINUTE_MS.toDouble()).roundToLong()
	ms < 2 * DAY_MS -> SpanUnit.Hours to (ms / HOUR_MS.toDouble()).roundToLong()
	else -> SpanUnit.Days to (ms / DAY_MS.toDouble()).roundToLong()
}

private const val SECOND_MS = 1000L
private const val MINUTE_MS = 60 * SECOND_MS
private const val HOUR_MS = 60 * MINUTE_MS
private const val DAY_MS = 24 * HOUR_MS

/** A year of a range's name is 365 days. */
private const val YEAR_MS = 365 * DAY_MS

/** The shortest range a name gives, an hour, and the longest but all of it, ten years. */
private const val LEAST_MS = HOUR_MS
private const val MOST_MS = 10 * YEAR_MS

/** The digits a name's number has at most: more can't be within ten years. */
private const val MOST_DIGITS = 6
