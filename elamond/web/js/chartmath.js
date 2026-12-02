// Where things fall on a chart and how its scale and time axis read (the app's ChartMath.kt). Pure.

/** Room above the highest point, so a line doesn't run along the top. */
const CHART_HEADROOM = 1.15;
/** Rows the dashed grid divides a chart into. */
export const CHART_GRID_ROWS = 4;

/** Where a moment falls on a chart `width` wide whose right edge is `tLast` and which spans `windowMs`. @param {number} t @param {number} tLast @param {number} windowMs @param {number} width */
export function chartX(t, tLast, windowMs, width) {
	return width - ((tLast - t) / windowMs) * width;
}

/** The moment at `x` on such a chart. @param {number} x @param {number} tLast @param {number} windowMs @param {number} width */
export function timeAtX(x, tLast, windowMs, width) {
	return tLast - Math.trunc(((width - x) / width) * windowMs);
}

/** The index of the time closest to `t` in the growing `times`, or -1 when there are none. @param {number[]} times @param {number} t */
export function nearestIndex(times, t) {
	if (times.length === 0) return -1;
	let lo = 0;
	let hi = times.length - 1;
	while (lo < hi) {
		const mid = (lo + hi) >>> 1;
		if (times[mid] < t) lo = mid + 1;
		else hi = mid;
	}
	return lo > 0 && Math.abs(t - times[lo - 1]) <= Math.abs(times[lo] - t) ? lo - 1 : lo;
}

/**
 * The point a pointer at moment `t` reads on a chart showing `from` to `to`: the nearest, or where
 * that is past an edge the one beside it inside; -1 for none shown.
 * @param {number[]} times @param {number} t @param {number} from @param {number} to
 */
export function nearestShown(times, t, from, to) {
	let i = nearestIndex(times, t);
	if (i < 0) return -1;
	if (times[i] > to) i--;
	else if (times[i] < from) i++;
	return i >= 0 && i < times.length && times[i] >= from && times[i] <= to ? i : -1;
}

/** The first point to draw from `tStart` on: the last one at or before it, so the line enters from the edge. @param {number[]} times @param {number} tStart */
export function firstVisibleIndex(times, tStart) {
	if (times.length === 0) return 0;
	let lo = 0;
	let hi = times.length - 1;
	while (lo < hi) {
		const mid = (lo + hi + 1) >>> 1;
		if (times[mid] <= tStart) lo = mid;
		else hi = mid - 1;
	}
	return lo;
}

/** The last point to draw up to `tEnd`: the first one at or after it, so the line leaves through the edge, else the last; -1 for none. @param {number[]} times @param {number} tEnd */
export function lastVisibleIndex(times, tEnd) {
	if (times.length === 0) return -1;
	let lo = 0;
	let hi = times.length - 1;
	while (lo < hi) {
		const mid = (lo + hi) >>> 1;
		if (times[mid] >= tEnd) hi = mid;
		else lo = mid + 1;
	}
	return lo;
}

// ---- zoom --------------------------------------------------------------------------------------

/**
 * @typedef {[number, number]} ZoomWindow
 * A chart's or a timeline's zoom: the part of the range shown it shows, its start and end as shares
 * of that range; [0, 1] for all of it. On a live chart it goes on with the range, and so with the
 * data. The app's ChartMath.kt works it out the same: fixtures/zoom.json holds the cases of both.
 */

/** The narrowest a zoom shows: a fiftieth of the range. */
export const ZOOM_LEAST = 1 / 50;
/** A zoom this wide or wider is all of the range: none. */
export const ZOOM_WHOLE = 0.999;

/**
 * The window after the moment under `from` (a share of the chart's width from its left) is brought
 * to `to` and the window made `factor` times narrower: a pinch, a double click or tap (2), a wheel,
 * a pan (1). Never narrower than ZOOM_LEAST nor out of the range; nearly all of it is all of it.
 * @param {ZoomWindow} win @param {number} from @param {number} to @param {number} factor @returns {ZoomWindow}
 */
export function zoomMoved(win, from, to, factor) {
	if (!(factor > 0) || !Number.isFinite(from) || !Number.isFinite(to)) return win;
	const span = win[1] - win[0];
	const next = Math.min(Math.max(span / factor, ZOOM_LEAST), 1);
	if (next >= ZOOM_WHOLE) return [0, 1];
	const at = win[0] + from * span;
	const start = Math.min(Math.max(at - to * next, 0), 1 - next);
	return [start, Math.min(start + next, 1)];
}

/** The window showing alone the part of the chart from `a` to `b` (shares of its width, either way round): a mouse's selection. @param {ZoomWindow} win @param {number} a @param {number} b @returns {ZoomWindow} */
export function zoomSelected(win, a, b) {
	const lo = Math.min(Math.max(Math.min(a, b), 0), 1);
	const hi = Math.min(Math.max(Math.max(a, b), 0), 1);
	return zoomMoved(win, (lo + hi) / 2, 0.5, 1 / (hi - lo));
}

/** The moments (Unix ms, whole) a window shows of a range from `start` to `end`. @param {ZoomWindow} win @param {number} start @param {number} end @returns {ZoomWindow} */
export function zoomShown(win, start, end) {
	return [Math.round(start + win[0] * (end - start)), Math.round(start + win[1] * (end - start))];
}

/** Whether a window shows less than all of the range. @param {ZoomWindow} win */
export function isZoomed(win) {
	return win[0] > 0 || win[1] < 1;
}

const NICE_STEPS = [1, 2, 2.5, 5, 10];

/** 1, 2, 2.5, 5, 10… so the scale label reads as a round number. @param {number} v */
export function niceCeiling(v) {
	if (Number.isNaN(v) || v <= 0) return 1;
	if (!Number.isFinite(v)) return Number.MAX_VALUE;
	let p = 1;
	while (p * 10 <= v) p *= 10;
	while (p > v) p /= 10;
	if (p === 0) return v;
	for (const m of NICE_STEPS) if (p * m >= v) return p * m;
	return p * 10;
}

/** The next power of two at or above `v`: 512 KiB, 1 MiB, 2 MiB… @param {number} v */
export function niceBinary(v) {
	let p = 1;
	while (p < v && Number.isFinite(p)) p *= 2;
	return Number.isFinite(p) ? p : Number.MAX_VALUE;
}

/**
 * The value at a chart's top: `maxValue` when the scale is fixed; otherwise the data's `top` with
 * headroom, never under `minScale`, rounded up (`binary` for bytes).
 * @param {number} top @param {number | null | undefined} maxValue @param {number} minScale @param {boolean} binary
 */
export function chartScale(top, maxValue, minScale, binary) {
	if (maxValue != null && Number.isFinite(maxValue) && maxValue > 0) return maxValue;
	const wanted = Math.max(top * CHART_HEADROOM, minScale);
	const scale = binary ? niceBinary(wanted) : niceCeiling(wanted);
	return Number.isNaN(scale) || scale <= 0 ? 1 : scale;
}

/**
 * A chart's scale from its bottom to its top: the top as `chartScale` has it; the bottom `minValue`
 * when given, else 0, or the least of the data with headroom when it is under 0. A top not above the
 * bottom (a `min` over all the data) goes up to the next round number over it. The app's
 * `chartRange` is the same: `fixtures/chart-range.json` holds the cases both are tested on (G181).
 * @param {number} least @param {number} top @param {number | null | undefined} minValue @param {number | null | undefined} maxValue
 * @param {number} minScale @param {boolean} binary
 * @returns {{ bottom: number, top: number }}
 */
export function chartRange(least, top, minValue, maxValue, minScale, binary) {
	const bottom = minValue != null && Number.isFinite(minValue) ? minValue : least < 0 ? -niceCeiling(-least * CHART_HEADROOM) : 0;
	let up = chartScale(top, maxValue, minScale, binary);
	if (up <= bottom) up = bottom > 0 ? niceCeiling(bottom * CHART_HEADROOM) : bottom + 1;
	return { bottom, top: up };
}

// ---- time axes ---------------------------------------------------------------------------------

/** @typedef {'time' | 'day' | 'month' | 'year'} TickUnit */

/** Steps between labels: n of a unit, each label at a round local moment of it. */
const TICK_STEPS = /** @type {const} */ ([
	['minute', 1, 'time'], ['minute', 2, 'time'], ['minute', 5, 'time'], ['minute', 10, 'time'], ['minute', 15, 'time'], ['minute', 30, 'time'],
	['hour', 1, 'time'], ['hour', 2, 'time'], ['hour', 3, 'time'], ['hour', 6, 'time'], ['hour', 12, 'time'],
	['day', 1, 'day'], ['day', 2, 'day'], ['week', 1, 'day'], ['week', 2, 'day'],
	['month', 1, 'month'], ['month', 2, 'month'], ['month', 3, 'month'], ['month', 6, 'month'],
	['year', 1, 'year'], ['year', 2, 'year'], ['year', 5, 'year'], ['year', 10, 'year'],
]);

const DAY_MS = 86_400_000;
/** 1970-01-05, the epoch's first Monday, as a day of the epoch. */
const FIRST_MONDAY = 4;

/** Days since the epoch of the local date of `d`. @param {Date} d */
function epochDay(d) {
	return Math.round(Date.UTC(d.getFullYear(), d.getMonth(), d.getDate()) / DAY_MS);
}

/** @param {number} a @param {number} n */
function floorMod(a, n) {
	return ((a % n) + n) % n;
}

/** The round local moment of a step at or before `ms`. @param {string} unit @param {number} n @param {number} ms */
function firstTick(unit, n, ms) {
	const d = new Date(ms);
	const day = new Date(d.getFullYear(), d.getMonth(), d.getDate());
	switch (unit) {
		case 'minute':
			return new Date(d.getFullYear(), d.getMonth(), d.getDate(), d.getHours(), d.getMinutes() - (d.getMinutes() % n));
		case 'hour':
			return new Date(d.getFullYear(), d.getMonth(), d.getDate(), d.getHours() - (d.getHours() % n));
		case 'day':
			return new Date(day.getFullYear(), day.getMonth(), day.getDate() - floorMod(epochDay(day), n));
		case 'week': {
			const monday = new Date(day.getFullYear(), day.getMonth(), day.getDate() - floorMod(day.getDay() - 1, 7));
			const weeks = Math.floor((epochDay(monday) - FIRST_MONDAY) / 7);
			return new Date(monday.getFullYear(), monday.getMonth(), monday.getDate() - 7 * floorMod(weeks, n));
		}
		case 'month':
			return new Date(day.getFullYear(), day.getMonth() - (day.getMonth() % n), 1);
		default:
			return new Date(day.getFullYear() - floorMod(day.getFullYear(), n), 0, 1);
	}
}

/** `d` a step later, by the local calendar. @param {Date} d @param {string} unit @param {number} n */
function plus(d, unit, n) {
	const y = d.getFullYear();
	const m = d.getMonth();
	const day = d.getDate();
	switch (unit) {
		case 'minute':
			return new Date(y, m, day, d.getHours(), d.getMinutes() + n);
		case 'hour': {
			// By the local clock, so labels stay on round hours across a change of the clocks (G178);
			// an hour the clocks repeat or skip goes on in time all the same.
			const next = new Date(y, m, day, d.getHours() + n);
			return next.getTime() > d.getTime() ? next : new Date(d.getTime() + n * 3_600_000);
		}
		case 'day':
			return new Date(y, m, day + n);
		case 'week':
			return new Date(y, m, day + 7 * n);
		case 'month':
			return new Date(y, m + n, 1);
		default:
			return new Date(y + n, 0, 1);
	}
}

/**
 * The labels of a time axis from `start` to `end` (Unix ms), at most `most` of them: at round
 * moments of the browser's clock (every 6 hours from midnight, each Monday, each first of a
 * month), the shortest step that keeps to `most`. None when `most` is under 1 or the axis spans nothing.
 * @param {number} start @param {number} end @param {number} most @returns {{ unit: TickUnit, times: number[] }}
 */
export function timeTicks(start, end, most) {
	/** @type {{ unit: TickUnit, times: number[] }} */
	const none = { unit: 'time', times: [] };
	if (most < 1 || !(end > start) || !Number.isFinite(start) || !Number.isFinite(end)) return none;
	for (const [unit, n, reads] of TICK_STEPS) {
		let at = firstTick(unit, n, start);
		const times = [];
		let fits = true;
		for (let guard = 0; guard < 100_000; guard++) {
			const ms = at.getTime();
			if (Number.isNaN(ms)) return none;
			if (ms > end) break;
			if (ms >= start) {
				if (times.length === most) {
					fits = false;
					break;
				}
				times.push(ms);
			}
			at = plus(at, unit, n);
		}
		if (fits) return { unit: reads, times };
	}
	return none;
}

/**
 * Where the labels of an axis `width` wide go: each centred on its x, kept inside the axis; one
 * that would come closer than `gap` to the one before is left out. Each shown label's index and left edge.
 * @param {number[]} xs @param {number[]} widths @param {number} width @param {number} gap @returns {[number, number][]}
 */
export function axisLabels(xs, widths, width, gap) {
	/** @type {[number, number][]} */
	const out = [];
	let right = -Infinity;
	for (let i = 0; i < xs.length; i++) {
		const left = Math.min(Math.max(xs[i] - widths[i] / 2, 0), Math.max(0, width - widths[i]));
		if (left < right + gap) continue;
		out.push([i, left]);
		right = left + widths[i];
	}
	return out;
}

/** The left edge of a tooltip `boxWidth` wide, centred on `x` but inside a chart `width` wide. @param {number} x @param {number} boxWidth @param {number} width */
export function tooltipLeft(x, boxWidth, width) {
	return Math.min(Math.max(x - boxWidth / 2, 0), Math.max(0, width - boxWidth));
}
