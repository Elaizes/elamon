// `timeline`: when a source was on line, on battery, or nothing was known, as a bar over its range:
// live, the stream's segments; a long range, the computer's, carried on to now by the stream's.
// Under it the time, and each state's duration, share of the known time, or both (`legend`); a
// pointer on it reads one stretch. It zooms as a graph does (zoom.js), the legend telling the part shown.
import { h, setText, setStyle } from '../dom.js';
import { card, captionLine, captionOf } from './common.js';
import { sharpCanvas, cssColor } from './canvas.js';
import { drawAxis, longRange } from './graph.js';
import { zoomable } from './zoom.js';
import { rangeChips, rangeLabel, spanLabel } from '../history.js';
import { isZoomed, zoomShown } from '../chartmath.js';
import { stretches, stretchAt, timeIn, legendEntries, legendMode, splice, TIMELINE_STATES } from '../timeline.js';
import { S, fill } from '../strings.js';
import * as F from '../format.js';
import { TIMELINE_DEFAULT_S } from '../consts.js';

/** The least width a stretch is drawn, to be seen at all. */
const STRETCH_MIN_PX = 2;

/** @param {string} state */
function stateColor(state) {
	return state === 'line' ? 'var(--good)' : state === 'battery' ? 'var(--warn)' : 'var(--surface-2)';
}

/** @param {string} state */
function stateLabel(state) {
	return state === 'line' ? S.panels.timelineLine : state === 'battery' ? S.panels.timelineBattery : S.panels.timelineNone;
}

/** "On battery · 12 min", "On battery · 4%", "On battery · 4% · 12 min". @param {import('../timeline.js').LegendEntry} e */
function legendText(e) {
	const told = [e.share != null ? F.share(e.share) : null, e.seconds != null ? F.duration(e.seconds) : null].filter(Boolean).join(' · ');
	return fill(S.panels.timelineLegend, stateLabel(e.state), told);
}

/** @param {import('./common.js').Widget} w @param {import('./common.js').Env} env @returns {import('./common.js').Instance} */
export function create(w, env) {
	const liveMs = (typeof w.range === 'number' && w.range > 0 ? w.range : TIMELINE_DEFAULT_S) * 1000;
	const range = longRange(w, env, rangeChips(liveMs, w.ranges), {
		read: (r) => ({ from: r.from, to: r.to, segments: /** @type {import('../timeline.js').Segment[]} */ (Array.isArray(r.segments) ? r.segments : []) }),
		shown: () => redraw(),
		// Another range shows all of itself.
		picked: () => zoom.reset(),
	});
	const mode = legendMode(w.legend);
	/** @type {import('../timeline.js').Segment[]} */
	let live = [];
	/** What the bar shows: the segments, and the moments from `start` to `end` (the range, or the part of it zoomed in). */
	/** @type {{ segments: import('../timeline.js').Segment[], start: number, end: number }} */
	let view = { segments: [], start: 0, end: 0 };
	/** @type {number | null} */
	let pointerX = null;

	const { el, body } = card(w, env);
	const touched = h('p', { class: 'timeline-touched' });
	touched.hidden = true;
	const legends = h('div', { class: 'legends' });
	const cap = captionLine();
	const bar = sharpCanvas('timeline-bar', (ctx, width, height) => {
		const all = stretches(view.segments, view.start, view.end, width, STRETCH_MIN_PX);
		ctx.fillStyle = cssColor(el, stateColor('none'));
		ctx.fillRect(0, 0, width, height);
		for (const wide of [false, true]) {
			for (const st of all) {
				if (st.widened !== wide) continue;
				ctx.fillStyle = cssColor(el, stateColor(st.segment.state));
				ctx.fillRect(st.x0, 0, st.x1 - st.x0, height);
			}
		}
		if (pointerX != null) {
			ctx.fillStyle = cssColor(el, 'var(--text)');
			ctx.fillRect(Math.round(pointerX), 0, 1, height);
			const i = stretchAt(all, pointerX);
			const seg = i >= 0 ? all[i].segment : null;
			touched.hidden = !seg;
			legends.hidden = !!seg;
			if (seg) setText(touched, stretchText(seg));
		} else {
			touched.hidden = true;
			legends.hidden = false;
		}
		axis.redraw();
	});
	bar.el.setAttribute('role', 'img');
	// Not in the order of Tab; where the focus goes from Reset zoom on a timeline without ranges to pick.
	bar.el.tabIndex = -1;
	const axis = sharpCanvas('chart-axis', (ctx, width) => {
		if (view.segments.length && view.end > view.start) drawAxis(ctx, width, view.start, view.end, cssColor(el, 'var(--muted)'), zoom.room());
	});
	axis.el.setAttribute('aria-hidden', 'true');
	const wrap = h('div', { class: 'chart-wrap' }, bar.el);
	const zoom = zoomable(wrap, { memory: env.memory, id: w.id, shown: () => range.drawn, changed: () => redraw(), after: () => range.checked || bar.el });
	// After the zoom's own: no stretch read while a selection or a pinch goes on.
	wrap.addEventListener('pointermove', (e) => {
		pointerX = zoom.reading(e);
		bar.redraw();
	});
	wrap.addEventListener('pointerleave', () => {
		pointerX = null;
		bar.redraw();
	});

	if (range.chips) body.append(range.chips);
	body.append(range.note, wrap, axis.el, touched, legends, cap.el);

	/** One stretch as a pointer reads it: "On battery · 16/11/2026, 14:02 – 14:14 · 12 min". @param {import('../timeline.js').Segment} s */
	function stretchText(s) {
		const sameDay = new Date(s.from).toDateString() === new Date(s.to).toDateString();
		const to = sameDay ? new Date(s.to).toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' }) : F.time(s.to, true);
		return fill(S.panels.timelineTouched, stateLabel(s.state), F.time(s.from, true), to, F.duration(Math.trunc((s.to - s.from) / 1000)));
	}

	function redraw() {
		const long = range.long;
		const history = long ? long.data : null;
		const segments = !long ? live : history ? splice(history.segments, history.to, live) : [];
		const end = Math.max(segments.length ? segments[segments.length - 1].to : 0, history ? history.to : 0);
		const start = history && long && long.key === 'all' ? history.from : end - (long && long.chip.range && long.chip.range.ms != null ? long.chip.range.ms : liveMs);
		const win = zoom.win();
		const [from, to] = zoomShown(win, start, end);
		view = { segments, start: from, end: to };
		// The legend tells the part shown.
		const totals = segments.length ? timeIn(segments, from, to) : new Map();
		const entries = legendEntries(totals, mode, TIMELINE_STATES);
		legends.replaceChildren(
			...entries.map((e) => {
				const dot = h('span', { class: 'legend-dot', 'aria-hidden': 'true' });
				setStyle(dot, { background: stateColor(e.state) });
				return h('span', { class: 'legend' }, dot, h('span', { class: 'legend-text' }, legendText(e)));
			}),
		);
		const span = long ? rangeLabel(long.chip) : spanLabel(liveMs);
		const told = entries.map(legendText).join(', ');
		bar.el.setAttribute('aria-label', isZoomed(win) ? fill(S.panels.chartZoomed, spanLabel(to - from), span, told) : fill(S.panels.chartSummary, span, told));
		bar.redraw();
	}

	/** @param {import('./common.js').WidgetState | undefined} s @param {import('./common.js').Data | null} data */
	function show(s, data) {
		live = s && Array.isArray(s.segments) ? s.segments : [];
		if (data) range.line(!!data.history);
		cap.set(captionOf(w, s));
		redraw();
	}
	show(undefined, null);

	return {
		el,
		update: (s, data) => show(s, data),
		clear() {
			range.drop();
			show(undefined, null);
		},
		destroy() {
			range.destroy();
			bar.destroy();
			axis.destroy();
		},
	};
}
