// `graph`: lines over time with the newest values. Small, a tile without a grid (the overview's
// network); medium or large, a card with a grid, the long ranges `/api/v1/history` gives beside its
// own, a time axis on those, and a finger or pointer reading the values at a moment.
import { h, setText, setStyle } from '../dom.js';
import { api } from '../api.js';
import { card, captionLine, accent, chips, captionOf } from './common.js';
import { sharpCanvas, cssColor } from './canvas.js';
import { drawChart } from './chart.js';
import { Hist, keptHist, rangeChips, spanParts } from '../history.js';
import { timeTicks, axisLabels, nearestIndex, timeAtX, chartX, tooltipLeft } from '../chartmath.js';
import { errorText } from '../errors.js';
import { S, fill } from '../strings.js';
import * as F from '../format.js';

const AXIS_SPACING = 72;
const AXIS_GAP = 8;

/** What a range chip says: "10 min", "24 h", "7 days", "Year", "All". @param {import('../history.js').RangeChip} chip */
export function rangeLabel(chip) {
	if (chip.range && chip.range.key === '1y') return S.panels.rangeYear;
	if (chip.range && chip.range.key === 'all') return S.panels.rangeAll;
	return spanLabel(chip.ms);
}

/** A span as a chip says it. @param {number} ms */
export function spanLabel(ms) {
	const [unit, n] = spanParts(ms);
	if (unit === 's') return fill(S.panels.rangeSeconds, n);
	if (unit === 'min') return fill(S.panels.rangeMinutes, n);
	if (unit === 'h') return fill(S.panels.rangeHours, n);
	return fill(n === 1 ? S.panels.rangeDay : S.panels.rangeDays, n);
}

/** How long ago, for a live chart's pointer. @param {number} seconds */
function ago(seconds) {
	if (seconds < 2) return S.panels.chartNow;
	return fill(S.panels.chartAgo, seconds < 60 ? fill(S.panels.rangeSeconds, seconds) : F.duration(seconds));
}

/** A time axis's label. @param {'time' | 'day' | 'month' | 'year'} unit @param {number} ms */
export function tickText(unit, ms) {
	const d = new Date(ms);
	if (unit === 'time') return d.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' });
	if (unit === 'day') return d.toLocaleDateString(undefined, { day: 'numeric', month: 'short' });
	if (unit === 'month') return d.toLocaleDateString(undefined, { month: 'short' });
	return d.toLocaleDateString(undefined, { year: 'numeric' });
}

/**
 * The moments from `start` to `end` under a chart as wide, at round times of the browser's clock.
 * @param {CanvasRenderingContext2D} ctx @param {number} width @param {number} start @param {number} end @param {string} color
 */
export function drawAxis(ctx, width, start, end, color) {
	const ticks = timeTicks(start, end, Math.floor(width / AXIS_SPACING));
	ctx.font = '11px system-ui, sans-serif';
	ctx.fillStyle = color;
	ctx.textBaseline = 'top';
	const texts = ticks.times.map((t) => tickText(ticks.unit, t));
	const xs = ticks.times.map((t) => ((t - start) / (end - start)) * width);
	const widths = texts.map((t) => ctx.measureText(t).width);
	for (const [i, left] of axisLabels(xs, widths, width, AXIS_GAP)) ctx.fillText(texts[i], left, 2);
}

/**
 * A widget's long ranges beside its live one: their chips (none for none), the one picked kept in
 * the page's memory, the computer asked for it, and a note while it loads or when it couldn't, which
 * goes back to the live range. `read` makes of an answer what the widget draws, `shown` draws it
 * again; with `why`, the note's title says why it couldn't.
 * @template T
 * @param {import('./common.js').Widget} w @param {import('./common.js').Env} env @param {import('../history.js').RangeChip[]} chipsOf
 * @param {{ read: (r: any, chip: import('../history.js').RangeChip) => T, shown: () => void, why?: boolean }} opts
 */
export function longRange(w, env, chipsOf, { read, shown, why = false }) {
	const memoryKey = `${w.id}#range`;
	const note = h('p', { class: 'graph-note muted' });
	note.hidden = true;
	/** @type {{ key: string, chip: import('../history.js').RangeChip, data: T | null, loading: boolean } | null} */
	let long = null;
	let fetches = 0;
	/** Shown again after a drop or a hidden page: a long range is asked for anew with the next line. */
	let stale = false;

	/** @type {ReturnType<typeof chips> | null} */
	let picker = null;
	if (chipsOf.length) {
		picker = chips(S.panels.rangeChips, chipsOf.map((c) => ({ value: c.range ? c.range.key : '', text: rangeLabel(c) })), '', (key) => pick(key));
		if (!env.live) picker.el.setAttribute('aria-disabled', 'true');
		const kept = env.memory.get(memoryKey);
		if (kept && env.live && chipsOf.some((c) => c.range && c.range.key === kept)) {
			picker.select(kept);
			queueMicrotask(() => pick(kept));
		}
	}

	/** Shows the live range (key '') or a long one, asking the computer for it. @param {string} key */
	function pick(key) {
		if (!env.live) {
			picker?.select(long ? long.key : '');
			return;
		}
		env.memory.set(memoryKey, key || null);
		if (!key) {
			long = null;
			showNote();
			shown();
			return;
		}
		const chip = chipsOf.find((c) => c.range && c.range.key === key);
		if (!chip) return;
		long = { key, chip, data: long && long.key === key ? long.data : null, loading: true };
		showNote();
		fetchLong();
	}

	async function fetchLong() {
		if (!long) return;
		const asked = long;
		const n = ++fetches;
		try {
			const r = await api(`/api/v1/history?widget=${encodeURIComponent(w.id)}&range=${encodeURIComponent(asked.key)}`);
			if (n !== fetches || long !== asked) return;
			asked.data = read(r, asked.chip);
			asked.loading = false;
		} catch (e) {
			if (n !== fetches || long !== asked) return;
			asked.loading = false;
			if (!asked.data) {
				setText(note, fill(S.panels.rangeFailed, rangeLabel(asked.chip)));
				note.hidden = false;
				if (why) note.title = errorText(e);
				long = null;
				picker?.select('');
				shown();
				return;
			}
		}
		showNote();
		shown();
	}

	function showNote() {
		const loading = !!long && long.loading && !long.data;
		note.hidden = !loading;
		setText(note, loading ? S.panels.loading : '');
	}

	return {
		chips: picker ? picker.el : null,
		note,
		/** The long range picked, with the computer's answer once there is one; null for the live range. */
		get long() {
			return long;
		},
		/** A data line: one of a new stream or dashboard (`anew`), or the first after a drop, asks for the long range again, as it may have moved on. @param {boolean} anew */
		line(anew) {
			if ((anew || stale) && long && env.live) fetchLong();
			stale = false;
		},
		/** A drop or a hidden page: the long range is asked for anew with the next line. */
		drop() {
			stale = true;
		},
		destroy() {
			fetches++;
		},
	};
}

/** @param {import('./common.js').Widget} w @param {import('./common.js').Env} env @returns {import('./common.js').Instance} */
export function create(w, env) {
	const series = Array.isArray(w.series) && w.series.length ? w.series : [{}];
	const first = series[0];
	const small = w.height === 'small';
	const liveMs = (typeof w.range === 'number' && w.range > 0 ? w.range : env.historyMs / 1000) * 1000;
	const live = keptHist(env.memory, w.id, series.length, liveMs, env.intervalMs);
	const binary = first.format === 'bytes' || first.format === 'rate';
	const floor = typeof w.floor === 'number' ? w.floor : 1;
	const colorOf = (/** @type {any} */ ser) => accent(ser.color || w.color);
	const range = longRange(w, env, small ? [] : rangeChips(liveMs, w.ranges), {
		read(r, chip) {
			const span = chip.range && chip.range.ms != null ? chip.range.ms : Math.max(r.to - r.from, 60_000);
			const hist = new Hist(series.length, span, r.step_ms || env.intervalMs);
			hist.replace({ t: r.t || [], v: r.v || [] });
			return { hist, step: r.step_ms || 0 };
		},
		shown: () => chart.redraw(),
		why: true,
	});
	/** The long range's answer from the computer, once there is one. */
	const answer = () => range.long?.data ?? null;
	/** @type {import('./common.js').WidgetState | undefined} */
	let last;

	const now = h('span', { class: 'graph-now' });
	const { el, body } = card(w, env, { tile: small, trailing: !small && series.length === 1 ? now : undefined });
	const empty = h('p', { class: 'graph-empty muted' });
	empty.hidden = true;
	const cap = captionLine();

	// The figures of a small graph, each series' over its line.
	const figures = series.map((ser) => {
		const value = h('span', { class: 'fig-num' });
		const unit = h('span', { class: 'fig-unit' });
		// Its colour on a dot, its words in the text's colour (a metric's colour is too light for words on a tile).
		const swatch = h('span', { class: 'legend-dot', 'aria-hidden': 'true' });
		setStyle(swatch, { background: colorOf(ser) });
		const label = h('span', { class: 'graph-series-label' }, swatch, ser.label || '');
		return { el: h('div', { class: 'graph-figure' }, series.length > 1 || ser.label ? label : null, h('div', { class: 'fig' }, value, unit)), value, unit };
	});
	const legend = series.map((ser) => {
		const text = h('span', { class: 'legend-text' });
		const dot = h('span', { class: 'legend-dot', 'aria-hidden': 'true' });
		setStyle(dot, { background: colorOf(ser) });
		return { el: h('span', { class: 'legend' }, dot, text), text };
	});

	const hist = () => answer()?.hist ?? live;
	const chart = sharpCanvas(`chart${small ? ' small' : w.height === 'large' ? ' large' : ''}`, (ctx, width, height) => {
		const hh = hist();
		const got = answer();
		const lines = series.map((ser, k) => ({ t: hh.t, v: hh.v[k], color: cssColor(el, colorOf(ser)), gapMs: got ? got.step * 3 : hh.gapsMs() }));
		const max = last && typeof last.max === 'number' ? last.max : typeof w.max === 'number' ? w.max : null;
		const muted = cssColor(el, 'var(--muted)');
		const drawn = drawChart(ctx, width, height, {
			lines,
			windowMs: hh.windowMs,
			tLast: got ? Math.max(hh.lastTime, Date.now()) : undefined,
			maxValue: max,
			// The bottom the settings give it (G181); 0, or under it, otherwise.
			minValue: typeof w.min === 'number' ? w.min : null,
			minScale: floor,
			binary,
			grid: !small,
			gridColor: cssColor(el, 'var(--line)'),
			label: small ? undefined : (v) => F.number(v, first.format, first.unit),
			labelColor: muted,
		});
		scale = drawn.scale;
		tLast = drawn.tLast;
		if (pointerX != null) drawPointer(ctx, width, height);
		if (axis) axis.redraw();
	});
	chart.el.setAttribute('role', 'img');
	let scale = 1;
	let tLast = 0;
	/** @type {number | null} */
	let pointerX = null;
	const tip = h('div', { class: 'chart-tip', role: 'presentation' });
	tip.hidden = true;
	const wrap = h('div', { class: 'chart-wrap' }, chart.el, tip);
	/** @type {ReturnType<typeof sharpCanvas> | null} */
	let axis = null;
	if (!small) {
		axis = sharpCanvas('chart-axis', (ctx, width) => {
			const hh = hist();
			if (!answer() || !hh.size) return;
			drawAxis(ctx, width, tLast - hh.windowMs, tLast, cssColor(el, 'var(--muted)'));
		});
		axis.el.setAttribute('aria-hidden', 'true');
	}

	if (!small) {
		wrap.addEventListener('pointermove', (e) => {
			pointerX = e.offsetX;
			chart.redraw();
		});
		wrap.addEventListener('pointerleave', () => {
			pointerX = null;
			tip.hidden = true;
			chart.redraw();
		});
	}

	/** @param {CanvasRenderingContext2D} ctx @param {number} width @param {number} height */
	function drawPointer(ctx, width, height) {
		const hh = hist();
		const x0 = /** @type {number} */ (pointerX);
		const i = nearestIndex(hh.t, timeAtX(x0, tLast, hh.windowMs, width));
		if (i < 0) return;
		const t = hh.t[i];
		const x = Math.min(Math.max(chartX(t, tLast, hh.windowMs, width), 0), width);
		ctx.save();
		ctx.strokeStyle = cssColor(el, 'var(--muted)');
		ctx.lineWidth = 1;
		ctx.beginPath();
		ctx.moveTo(x + 0.5, 0);
		ctx.lineTo(x + 0.5, height);
		ctx.stroke();
		ctx.restore();
		const parts = [answer() ? F.time(t, true) : ago(Math.max(0, Math.round((tLast - t) / 1000)))];
		series.forEach((ser, k) => {
			const v = hh.v[k][i];
			if (v != null) parts.push([series.length > 1 ? ser.label : null, F.number(v, ser.format, ser.unit)].filter(Boolean).join(' '));
		});
		setText(tip, parts.join('  ·  '));
		tip.hidden = false;
		setStyle(tip, { left: `${tooltipLeft(x, tip.offsetWidth, width)}px` });
	}

	if (small) {
		body.append(empty, h('div', { class: 'graph-figures' }, ...figures.map((f) => f.el)), wrap, cap.el);
	} else {
		if (range.chips) body.append(range.chips);
		body.append(empty, range.note, wrap);
		if (axis) body.append(axis.el);
		if (series.length > 1) body.append(h('div', { class: 'legends' }, ...legend.map((l) => l.el)));
		body.append(cap.el);
	}

	function describe() {
		const hh = hist();
		const span = range.long ? rangeLabel(range.long.chip) : spanLabel(liveMs);
		const parts = series.map((ser, k) => {
			const vs = hh.v[k].filter((v) => v != null);
			const name = ser.label || w.label || '';
			if (!vs.length) return fill(S.panels.chartNoData, name);
			const newest = /** @type {number} */ (vs[vs.length - 1]);
			return fill(S.panels.chartSeries, name, F.number(newest, ser.format, ser.unit), F.number(Math.max(.../** @type {number[]} */ (vs)), ser.format, ser.unit));
		});
		chart.el.setAttribute('aria-label', fill(S.panels.chartSummary, span, parts.join('; ')));
	}

	/** @param {import('./common.js').WidgetState | undefined} s @param {import('./common.js').Data | null} data */
	function show(s, data) {
		last = s;
		const values = s && Array.isArray(s.v) ? s.v.map((x) => (typeof x === 'number' ? x : null)) : [];
		if (data) {
			const entry = data.history ? data.history[w.id] : undefined;
			if (entry) live.take(data.t, values, entry);
			else if (s) live.append(data.t, values);
			const got = answer();
			if (got && s) got.hist.appendEvery(data.t, values, got.step);
			// A new stream or dashboard: the long range is asked again, as it may have moved on.
			range.line(!!entry);
		}
		const text = s && typeof s.text === 'string' ? s.text : null;
		empty.hidden = !text;
		setText(empty, text || '');
		figures.forEach((f, k) => {
			const v = values[k];
			if (v == null) {
				setText(f.value, F.DASH);
				setText(f.unit, '');
			} else {
				const [a, b] = F.parts(v, series[k].format, series[k].unit);
				setText(f.value, a);
				setText(f.unit, b ? (b === '%' || b === '°C' || b === '°F' ? b : ` ${b}`) : '');
			}
		});
		legend.forEach((l, k) => {
			const v = values[k];
			setText(l.text, [series[k].label, v == null ? null : F.number(v, series[k].format, series[k].unit)].filter(Boolean).join(' '));
		});
		if (series.length === 1) {
			setText(now, values[0] == null ? '' : F.number(values[0], first.format, first.unit));
		}
		cap.set(captionOf(w, s));
		describe();
		chart.redraw();
	}
	show(undefined, null);

	return {
		el,
		update: (s, data) => show(s, data),
		clear() {
			range.drop();
			live.clear();
			answer()?.hist.clear();
			show(undefined, null);
		},
		destroy() {
			range.destroy();
			chart.destroy();
			axis?.destroy();
		},
	};
}
