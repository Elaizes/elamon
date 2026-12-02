// `graph`: lines over time with the newest values. Small, a tile without a grid (the overview's
// network); medium or large, a card with a grid, the long ranges `/api/v1/history` gives beside its
// own, a time axis on those, a finger or pointer reading the values at a moment, and a zoom (zoom.js).
import { h, setText, setStyle } from '../dom.js';
import { api } from '../api.js';
import { card, captionLine, accent, chips, captionOf } from './common.js';
import { sharpCanvas, cssColor } from './canvas.js';
import { drawChart } from './chart.js';
import { Hist, keptHist, rangeChips, rangeLabel, spanLabel } from '../history.js';
import { timeTicks, axisLabels, nearestShown, timeAtX, chartX, tooltipLeft, isZoomed, zoomShown } from '../chartmath.js';
import { zoomable } from './zoom.js';
import { errorText } from '../errors.js';
import { S, fill } from '../strings.js';
import * as F from '../format.js';

const AXIS_SPACING = 72;
const AXIS_GAP = 8;

/** How long ago, for a live chart's pointer. @param {number} seconds */
function ago(seconds) {
	if (seconds < 2) return S.panels.chartNow;
	return fill(S.panels.chartAgo, seconds < 60 ? fill(S.panels.rangeSeconds, seconds) : F.duration(seconds));
}

/** A time axis's label. @param {'time' | 'day' | 'month' | 'year'} unit @param {number} ms */
function tickText(unit, ms) {
	const d = new Date(ms);
	if (unit === 'time') return d.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' });
	if (unit === 'day') return d.toLocaleDateString(undefined, { day: 'numeric', month: 'short' });
	if (unit === 'month') return d.toLocaleDateString(undefined, { month: 'short' });
	return d.toLocaleDateString(undefined, { year: 'numeric' });
}

/**
 * The moments from `start` to `end` under a chart as wide, at round times of the browser's clock;
 * none in the `room` at its right end that Reset zoom takes.
 * @param {CanvasRenderingContext2D} ctx @param {number} width @param {number} start @param {number} end @param {string} color @param {number} [room]
 */
export function drawAxis(ctx, width, start, end, color, room = 0) {
	const ticks = timeTicks(start, end, Math.floor(width / AXIS_SPACING));
	ctx.font = '11px system-ui, sans-serif';
	ctx.fillStyle = color;
	ctx.textBaseline = 'top';
	const labels = ticks.times
		.map((t) => {
			const text = tickText(ticks.unit, t);
			return { text, x: ((t - start) / (end - start)) * width, width: ctx.measureText(text).width };
		})
		.filter((l) => room <= 0 || l.x + l.width / 2 <= width - room - AXIS_GAP);
	const at = axisLabels(
		labels.map((l) => l.x),
		labels.map((l) => l.width),
		width,
		AXIS_GAP,
	);
	for (const [i, left] of at) ctx.fillText(labels[i].text, left, 2);
}

/**
 * A widget's long ranges beside its live one: their chips (none for none), the one picked kept in
 * the page's memory, the computer asked for it, and a note while it loads or when it couldn't, which
 * goes back to the live range. `read` makes of an answer what the widget draws, `shown` draws it
 * again, `picked` hears a chip picked; with `why`, the note's title says why it couldn't.
 * @template T
 * @param {import('./common.js').Widget} w @param {import('./common.js').Env} env @param {import('../history.js').RangeChip[]} chipsOf
 * @param {{ read: (r: any, chip: import('../history.js').RangeChip) => T, shown: () => void, picked?: () => void, why?: boolean }} opts
 */
export function longRange(w, env, chipsOf, { read, shown, picked, why = false }) {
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
		picker = chips(S.panels.rangeChips, chipsOf.map((c) => ({ value: c.range ? c.range.key : '', text: rangeLabel(c) })), '', (key) => {
			// Where nothing is live (a preview) a chip picks nothing.
			if (env.live) picked?.();
			pick(key);
		});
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
		setText(note, loading ? S.core.loading : '');
	}

	return {
		chips: picker ? picker.el : null,
		note,
		/** The long range picked, with the computer's answer once there is one; null for the live range. */
		get long() {
			return long;
		},
		/** The name of the range drawn: the long one's once its answer is there, '' for the live one meanwhile. */
		get drawn() {
			return long && long.data ? long.key : '';
		},
		/** The chip checked, where the focus may go. */
		get checked() {
			return picker ? /** @type {HTMLElement | null} */ (picker.el.querySelector('[aria-checked="true"]')) : null;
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
		shown() {
			describe();
			chart.redraw();
		},
		// Another range shows all of itself.
		picked: () => zoom?.reset(),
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
	/** The right edge of the range drawn: its newest point, or now for a long range. @param {Hist} hh */
	const endOf = (hh) => (answer() ? Math.max(hh.lastTime, Date.now()) : hh.lastTime);
	const chart = sharpCanvas(`chart${small ? ' small' : w.height === 'large' ? ' large' : ''}`, (ctx, width, height) => {
		const hh = hist();
		const got = answer();
		const lines = series.map((ser, k) => ({ t: hh.t, v: hh.v[k], color: cssColor(el, colorOf(ser)), gapMs: got ? got.step * 3 : hh.gapsMs() }));
		const max = last && typeof last.max === 'number' ? last.max : typeof w.max === 'number' ? w.max : null;
		const muted = cssColor(el, 'var(--muted)');
		const drawn = drawChart(ctx, width, height, {
			lines,
			windowMs: hh.windowMs,
			tLast: got ? endOf(hh) : undefined,
			zoom: zoom ? zoom.win() : undefined,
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
		tLast = drawn.tLast;
		seen = [drawn.from, drawn.to];
		if (pointerX != null) drawPointer(ctx, width, height);
		if (axis) axis.redraw();
	});
	chart.el.setAttribute('role', 'img');
	// Not in the order of Tab; where the focus goes from Reset zoom on a graph without ranges to pick.
	chart.el.tabIndex = -1;
	let tLast = 0;
	/** The moments the chart shows: its range, or the part of it zoomed in. */
	let seen = [0, 0];
	/** @type {number | null} */
	let pointerX = null;
	const tip = h('div', { class: 'chart-tip', role: 'presentation' });
	tip.hidden = true;
	const wrap = h('div', { class: 'chart-wrap' }, chart.el, tip);
	// A medium or large graph zooms; a small one's tile (and a value's spark) doesn't.
	const zoom = small
		? null
		: zoomable(wrap, {
				memory: env.memory,
				id: w.id,
				shown: () => range.drawn,
				changed() {
					describe();
					chart.redraw();
				},
				after: () => range.checked || chart.el,
			});
	/** @type {ReturnType<typeof sharpCanvas> | null} */
	let axis = null;
	if (!small) {
		// The moments of a long range, and of a live one zoomed in.
		axis = sharpCanvas('chart-axis', (ctx, width) => {
			if (!hist().size || (!answer() && !(zoom && isZoomed(zoom.win())))) return;
			drawAxis(ctx, width, seen[0], seen[1], cssColor(el, 'var(--muted)'), zoom ? zoom.room() : 0);
		});
		axis.el.setAttribute('aria-hidden', 'true');
	}

	if (zoom) {
		// After the zoom's own: no value read while a selection or a pinch goes on.
		wrap.addEventListener('pointermove', (e) => {
			pointerX = zoom.reading(e);
			if (pointerX == null) tip.hidden = true;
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
		const [from, to] = seen;
		const span = Math.max(to - from, 1);
		const i = nearestShown(hh.t, timeAtX(x0, to, span, width), from, to);
		if (i < 0) {
			tip.hidden = true;
			return;
		}
		const t = hh.t[i];
		const x = Math.min(Math.max(chartX(t, to, span, width), 0), width);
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

	/** For a screen reader: the range, or the part of it zoomed in ("3 h of 24 h"), and each series' newest and peak there. */
	function describe() {
		const hh = hist();
		const span = range.long && range.long.data ? rangeLabel(range.long.chip) : spanLabel(liveMs);
		/** @type {import('../chartmath.js').ZoomWindow} */
		const win = zoom ? zoom.win() : [0, 1];
		const zoomed = isZoomed(win);
		const end = endOf(hh);
		const [from, to] = zoomed && Number.isFinite(end) ? zoomShown(win, end - hh.windowMs, end) : [-Infinity, Infinity];
		const parts = series.map((ser, k) => {
			const vs = hh.v[k].filter((v, i) => v != null && hh.t[i] >= from && hh.t[i] <= to);
			const name = ser.label || w.label || '';
			if (!vs.length) return fill(S.panels.chartNoData, name);
			const newest = /** @type {number} */ (vs[vs.length - 1]);
			return fill(S.panels.chartSeries, name, F.number(newest, ser.format, ser.unit), F.number(Math.max(.../** @type {number[]} */ (vs)), ser.format, ser.unit));
		}).join('; ');
		const part = spanLabel(Math.round((win[1] - win[0]) * hh.windowMs));
		chart.el.setAttribute('aria-label', zoomed ? fill(S.panels.chartZoomed, part, span, parts) : fill(S.panels.chartSummary, span, parts));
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
				setText(f.unit, F.unitAfter(b));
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
