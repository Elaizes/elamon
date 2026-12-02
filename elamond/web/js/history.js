// A graph's (or a spark's) points as the page keeps them (the app's Hist.kt), and the long ranges
// `/api/v1/history` answers (HistoryRanges.kt). Pure: no DOM.
import { S, fill } from './strings.js';

const SECOND_MS = 1000;
const MINUTE_MS = 60 * SECOND_MS;
const HOUR_MS = 60 * MINUTE_MS;
const DAY_MS = 24 * HOUR_MS;
/** A year of a range's name is 365 days. */
const YEAR_MS = 365 * DAY_MS;

/** The shortest range a name gives, an hour, and the longest but `all`, ten years (the service's range.rs). */
export const RANGE_LEAST_MS = HOUR_MS;
export const RANGE_MOST_MS = 10 * YEAR_MS;
/** A range's name: a whole number without a leading zero, of at most six ASCII digits (more can't be within ten years), and its unit. */
const RANGE_NAME = /^([1-9][0-9]{0,5})([hdy])$/;
const RANGE_UNIT_MS = { h: HOUR_MS, d: DAY_MS, y: YEAR_MS };

/**
 * @typedef {{ key: string, ms: number | null, unit: 'h' | 'd' | 'y' | 'all', n: number | null }} HistoryRange
 * A long range by its name (`key`): `ms` null for all of it; `unit` and `n` as the name says it.
 * One of the chips over a graph or a timeline: its own range, live (`range` null), or a long one.
 * @typedef {{ range: HistoryRange | null, ms: number }} RangeChip
 */

/**
 * The long range a name in `ranges` (or `range` of `/api/v1/history`) says, or null for what is no
 * range's name (docs/protocol.md, "Range names"): `all`, or a whole number without a leading zero
 * and `h`, `d` or `y` (365 days), an hour to ten years long. The service and the app read them the
 * same way; fixtures/range-names.json holds what all three are tested on.
 * @param {unknown} name @returns {HistoryRange | null}
 */
export function historyRange(name) {
	if (name === 'all') return { key: 'all', ms: null, unit: 'all', n: null };
	if (typeof name !== 'string') return null;
	const m = RANGE_NAME.exec(name);
	if (!m) return null;
	const unit = /** @type {'h' | 'd' | 'y'} */ (m[2]);
	const n = Number(m[1]);
	const ms = n * RANGE_UNIT_MS[unit];
	return ms >= RANGE_LEAST_MS && ms <= RANGE_MOST_MS ? { key: name, ms, unit, n } : null;
}

/**
 * The chips of a graph or timeline whose own range is `liveMs` and which offers `ranges`: its own
 * and the long ones whose names the page reads, shortest first; of two as long, the first named;
 * none as long as its own. None where it offers none (a small graph, a service before 0.7), or
 * only its own would be left.
 * @param {number} liveMs @param {string[] | null | undefined} ranges @returns {RangeChip[]}
 */
export function rangeChips(liveMs, ranges) {
	/** @type {Map<number, HistoryRange>} */
	const long = new Map();
	for (const name of Array.isArray(ranges) ? ranges : []) {
		const r = historyRange(name);
		if (!r) continue;
		const ms = r.ms ?? Number.MAX_SAFE_INTEGER;
		if (ms !== liveMs && !long.has(ms)) long.set(ms, r);
	}
	if (long.size === 0) return [];
	/** @type {RangeChip[]} */
	const chips = [...long].map(([ms, range]) => ({ range, ms }));
	chips.push({ range: null, ms: liveMs });
	return chips.sort((a, b) => a.ms - b.ms);
}

/**
 * How a long range's chip says it, from its name: a unit and a count, `['all', null]` for all of
 * it. @param {HistoryRange} range @returns {[HistoryRange['unit'], number | null]}
 */
export function rangeParts(range) {
	return [range.unit, range.n];
}

/** What a range chip says: "10 min", "36 h", "1 day", "7 days", "Year", "2 years", "All". @param {RangeChip} chip */
export function rangeLabel(chip) {
	const r = chip.range;
	if (!r) return spanLabel(chip.ms);
	const [unit, n] = rangeParts(r);
	if (unit === 'all' || n == null) return S.panels.rangeAll;
	if (unit === 'y') return n === 1 ? S.panels.rangeYear : fill(S.panels.rangeYears, n);
	if (unit === 'd') return fill(n === 1 ? S.panels.rangeDay : S.panels.rangeDays, n);
	return fill(S.panels.rangeHours, n);
}

/** A span as a chip says it: a widget's own range, a part of one zoomed in. @param {number} ms */
export function spanLabel(ms) {
	const [unit, n] = spanParts(ms);
	if (unit === 's') return fill(S.panels.rangeSeconds, n);
	if (unit === 'min') return fill(S.panels.rangeMinutes, n);
	if (unit === 'h') return fill(S.panels.rangeHours, n);
	return fill(n === 1 ? S.panels.rangeDay : S.panels.rangeDays, n);
}

/**
 * A span as a chip says it: seconds under a minute, minutes under an hour, hours under two days,
 * then days; rounded. @param {number} ms @returns {['s' | 'min' | 'h' | 'd', number]}
 */
export function spanParts(ms) {
	if (ms < MINUTE_MS) return ['s', Math.round(ms / SECOND_MS)];
	if (ms < HOUR_MS) return ['min', Math.round(ms / MINUTE_MS)];
	if (ms < 2 * DAY_MS) return ['h', Math.round(ms / HOUR_MS)];
	return ['d', Math.round(ms / DAY_MS)];
}

/**
 * The points a view kept of widget `id` (in a page's `memory`), so a dashboard drawn again (the
 * settings changed) goes on with them; new ones where there were none, or of another shape.
 * @param {Map<string, any>} memory @param {string} id @param {number} series @param {number} windowMs @param {number} stepHintMs
 */
export function keptHist(memory, id, series, windowMs, stepHintMs) {
	const key = `${id}#points`;
	const had = memory.get(key);
	if (had instanceof Hist && had.series === Math.max(1, series)) {
		had.setWindow(windowMs);
		had.stepHintMs = stepHintMs;
		return had;
	}
	const h = new Hist(series, windowMs, stepHintMs);
	memory.set(key, h);
	return h;
}

/** Only a memory guard: two hours at a point a second. The window decides what stays. */
export const MAX_POINTS = 7200;
/** A step this many times the usual one is a gap: no line across it. */
const GAP_FACTOR = 3;
/** The usual step is the median of this many steps on either side. */
const GAP_AROUND = 5;
const MIN_WINDOW_MS = 10_000;

/**
 * A graph's series by the service's clock, oldest first: `t` in Unix ms, `v[k]` one array per
 * series, null where a value was missing. The service's history replaces it; each data line's
 * values are appended at its time, and what falls out of the window (the graph's range) is
 * dropped, keeping one point before it so a line still enters from the edge.
 */
export class Hist {
	/** @param {number} series @param {number} windowMs @param {number} [stepHintMs] how often points come */
	constructor(series, windowMs, stepHintMs = 1000) {
		this.series = Math.max(1, series);
		this.windowMs = Math.max(windowMs, MIN_WINDOW_MS);
		this.stepHintMs = stepHintMs;
		/** @type {number[]} */
		this.t = [];
		/** @type {(number | null)[][]} */
		this.v = Array.from({ length: this.series }, () => []);
		/** Counts changes, for a drawing that has to tell a redraw apart. */
		this.version = 0;
		/** `gapsMs` as last worked out, and for which version and hint. */
		this.gaps = { key: '', ms: /** @type {number[]} */ ([]) };
	}

	get size() {
		return this.t.length;
	}

	get lastTime() {
		return this.t.length ? this.t[this.t.length - 1] : -Infinity;
	}

	/** @param {number} ms */
	setWindow(ms) {
		const w = Math.max(ms, MIN_WINDOW_MS);
		if (w === this.windowMs) return;
		this.windowMs = w;
		this.prune();
		this.version++;
	}

	clear() {
		this.t = [];
		this.v = Array.from({ length: this.series }, () => []);
		this.version++;
	}

	/** The service's record replaces the page's: it also covers the time nobody was watching. @param {{ t?: number[], v?: (number | null)[][] }} entry */
	replace(entry) {
		this.clear();
		const ts = entry.t || [];
		for (let i = 0; i < ts.length; i++) {
			if (this.t.length && ts[i] <= this.lastTime) continue;
			this.push(ts[i], (entry.v || []).map((s) => (s ? s[i] : null)));
		}
		this.prune();
		this.version++;
	}

	/**
	 * Adds `values` at `t`, newer than the last point; false for a time already there. A clock
	 * turned back by more than the whole window starts over.
	 * @param {number} t @param {(number | null | undefined)[]} values
	 */
	append(t, values) {
		if (this.t.length && t <= this.lastTime) {
			if (t >= this.lastTime - this.windowMs) return false;
			this.clear();
		}
		this.push(t, values);
		this.prune();
		this.version++;
		return true;
	}

	/** Adds `values` at `t` only once `stepMs` has passed since the newest point: a stream's points joining a long range's buckets. @param {number} t @param {(number | null | undefined)[]} values @param {number} stepMs */
	appendEvery(t, values, stepMs) {
		if (this.t.length && t - this.lastTime < stepMs) return false;
		return this.append(t, values);
	}

	/**
	 * A data line's points: its `history` when it has one (the first of a dashboard), and its own
	 * `values` at `t` where that doesn't reach so far, so the newest point is never left out.
	 * @param {number} t @param {(number | null | undefined)[]} values @param {{ t?: number[], v?: (number | null)[][] } | null | undefined} history
	 */
	take(t, values, history) {
		if (!history) {
			this.append(t, values);
			return;
		}
		this.replace(history);
		if (t > this.lastTime) this.append(t, values);
	}

	/**
	 * For each point, the longest step to it from the one before that is no gap: GAP_FACTOR times
	 * the usual step around it (the median of the GAP_AROUND steps on either side), never less than
	 * the hint's. Around, not over the whole graph: the service's history comes at two steps (a
	 * second for its last minutes, ten before them) and the stream's points soon outnumber the older
	 * ones, so one usual step made every step of the older part a gap, the line dots (G107).
	 * @returns {number[]}
	 */
	gapsMs() {
		const key = `${this.version}/${this.stepHintMs}`;
		if (this.gaps.key === key) return this.gaps.ms;
		const steps = this.t.slice(1).map((t, i) => t - this.t[i]);
		const ms = [Infinity];
		for (let k = 0; k < steps.length; k++) {
			const around = steps.slice(Math.max(0, k - GAP_AROUND), k + GAP_AROUND + 1).sort((a, b) => a - b);
			ms.push(GAP_FACTOR * Math.max(around[(around.length - 1) >> 1], this.stepHintMs));
		}
		this.gaps = { key, ms };
		return ms;
	}

	/** @param {number} t @param {(number | null | undefined)[]} values */
	push(t, values) {
		if (this.t.length >= MAX_POINTS) {
			this.t.shift();
			for (const s of this.v) s.shift();
		}
		this.t.push(t);
		for (let k = 0; k < this.series; k++) {
			const x = values[k];
			this.v[k].push(typeof x === 'number' && Number.isFinite(x) ? x : null);
		}
	}

	/** Drops what fell out of the window, keeping one point before it. */
	prune() {
		const from = this.lastTime - this.windowMs;
		let drop = 0;
		while (this.t.length - drop > 1 && this.t[drop + 1] <= from) drop++;
		if (drop > 0) {
			this.t.splice(0, drop);
			for (const s of this.v) s.splice(0, drop);
		}
	}
}
