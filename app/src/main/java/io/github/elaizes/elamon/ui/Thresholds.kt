package io.github.elaizes.elamon.ui

/**
 * How the bars and charts are scaled. Where a reading turns amber and red is the service's to say
 * (docs/config.md, "Levels"): it sends each value's level and how far it has turned toward the next.
 */
object Thresholds {
	const val PERCENT = 100f

	/** Room above the highest point, so a line doesn't run along the top. */
	const val CHART_HEADROOM = 1.15f

	/** Rows the dashed grid divides a chart into. */
	const val CHART_GRID_ROWS = 4

	/** A chart or a timeline zoomed in shows no less than this share of its range ([Zoom]). */
	const val ZOOM_LEAST = 1.0 / 50

	/** Zoomed out to this share of its range or more, a chart shows all of it again. */
	const val ZOOM_WHOLE = 0.999

	/** How much closer a double tap brings a chart. */
	const val ZOOM_DOUBLE_TAP = 2.0
}

/** Where a reading sits on the way from fine to too much. */
enum class Band { Good, GoodToWarn, Warn, WarnToHot, Hot }

/** A [band], and for the two that blend, how far across it the reading is, from 0 to 1. */
data class Level(val band: Band, val t: Float = 0f)

/**
 * The service's [level] ("normal", "warning", "critical") and [blend] (how far it has turned
 * toward the next, 0 to 1) as a colour band: normal turning is green to amber, warning turning is
 * amber to red. Null for no level; one this app doesn't know is as normal.
 */
fun levelOf(level: String?, blend: Double?): Level? {
	val b = (blend ?: 0.0).toFloat().coerceIn(0f, 1f)
	return when (level) {
		null -> null
		"warning" -> if (b > 0f) Level(Band.WarnToHot, b) else Level(Band.Warn)
		"critical" -> Level(Band.Hot)
		else -> if (b > 0f) Level(Band.GoodToWarn, b) else Level(Band.Good)
	}
}
