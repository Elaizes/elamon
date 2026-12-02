// A graph's or a timeline's zoom (the app's, on the cases of fixtures/zoom.json): the part of the
// range drawn that it shows, a window of chartmath.js. A mouse dragged over the chart shows the part
// it went over alone; Ctrl+wheel and a trackpad's pinch come closer or go back under the pointer; a
// horizontal wheel (or Shift+wheel) moves along while zoomed in; a double click comes twice as
// close. Two fingers pinch and move, a double tap comes twice as close. A plain wheel still scrolls
// the page, a click zooms nothing, and one finger or the pointer reads the values as before.
// "Reset zoom" over the chart's corner shows all of it again, as another range does. The zoom is
// kept in the page's memory, so a widget drawn again (a new `ui`, a drop) keeps it, and nowhere
// else: a dashboard left or a page loaded again shows all of the range.
import { h, setStyle } from '../dom.js';
import { S } from '../strings.js';
import { zoomMoved, zoomSelected, isZoomed } from '../chartmath.js';

/** How far a mouse moves pressed (CSS px) before it selects: less is a click, which zooms nothing. */
const DRAG_PX = 4;
/** How much closer a double click or a double tap comes. */
const DOUBLE_FACTOR = 2;
/** A tap is a finger lifted within this many ms of touching, having moved less than TAP_PX… */
const TAP_MS = 300;
const TAP_PX = 10;
/** …and two of them within TAP_MS and DOUBLE_TAP_PX of each other are a double tap. */
const DOUBLE_TAP_PX = 32;
/** A pixel of a Ctrl+wheel or a trackpad's pinch comes e^this closer; one turn counts WHEEL_MOST_PX at most. */
const WHEEL_ZOOM_PER_PX = 0.004;
const WHEEL_MOST_PX = 200;
/** A wheel's line in pixels (deltaMode 1; a page is the chart's height). */
const WHEEL_LINE_PX = 16;

/** @typedef {import('../chartmath.js').ZoomWindow} ZoomWindow */

/** @param {number} v @param {number} lo @param {number} hi */
function clamp(v, lo, hi) {
	return Math.min(Math.max(v, lo), hi);
}

/**
 * Zoom on `area`, the positioned box around a chart's canvas or a timeline's bar, as wide as it: the
 * selection's band and Reset zoom go in it. A zoom belongs to the range drawn when it was made
 * (`shown()`: '' for the widget's own, else the long range's name), and is none on another.
 * `changed` draws the widget again; `after` is where the focus goes when Reset zoom had it (the
 * range picked, or the chart itself where the widget has no ranges to pick).
 * @param {HTMLElement} area
 * @param {{ memory: Map<string, any>, id: string, shown: () => string, changed: () => void, after: () => HTMLElement }} opts
 */
export function zoomable(area, { memory, id, shown, changed, after }) {
	const memoryKey = `${id}#zoom`;
	/** @type {{ range: string, win: ZoomWindow }} */
	const kept = memory.get(memoryKey) || { range: '', win: [0, 1] };
	memory.set(memoryKey, kept);

	area.classList.add('zoomable');
	const band = h('div', { class: 'zoom-band', 'aria-hidden': 'true' });
	band.hidden = true;
	const reset = h('button', { type: 'button', class: 'zoom-reset' }, S.panels.zoomReset);
	reset.hidden = true;
	area.append(band, reset);

	/**
	 * A mouse's (or a pen's) press: where it went down, whether it has gone far enough to select, and
	 * whether the chart has its pointer yet (a mouse's pointer is the same for each press: the capture
	 * of the press before may be told lost only as this one starts).
	 * @type {{ id: number, x0: number, on: boolean, held: boolean } | null}
	 */
	let drag = null;
	/** The fingers on the chart, by pointer. @type {Map<number, { x: number, y: number }>} */
	const fingers = new Map();
	/** One finger down alone, which may be a tap. @type {{ id: number, x: number, y: number, t: number, moved: boolean } | null} */
	let press = null;
	/** The last tap: a second within reach makes a double one. @type {{ x: number, t: number } | null} */
	let tap = null;
	/** Two fingers' pinch, or Safari's trackpad's: the window it started from, the share under its middle, the fingers' distance. @type {{ win: ZoomWindow, at: number, apart: number } | null} */
	let pinch = null;
	/** Fingers pinched, and not all of them are up yet: the one left reads nothing, and is no tap. */
	let pinched = false;
	/** The kind of the pointer that last went down: a double tap may come as a dblclick too. */
	let kind = '';

	const width = () => area.clientWidth || 1;
	const xOf = (/** @type {MouseEvent} */ e) => e.clientX - area.getBoundingClientRect().left;
	const onButton = (/** @type {Event} */ e) => e.target instanceof Node && reset.contains(e.target);

	/** The window of the range drawn now; Reset zoom shown just while it is less than all of it. @returns {ZoomWindow} */
	function win() {
		/** @type {ZoomWindow} */
		const w = kept.range === shown() ? kept.win : [0, 1];
		const hide = !isZoomed(w);
		if (reset.hidden !== hide) reset.hidden = hide;
		return w;
	}

	/** @param {ZoomWindow} next */
	function set(next) {
		const was = win();
		kept.range = shown();
		kept.win = next;
		win();
		if (next[0] !== was[0] || next[1] !== was[1]) changed();
	}

	/** Twice as close around `x` (CSS px from the left). @param {number} x */
	function closer(x) {
		const at = x / width();
		set(zoomMoved(win(), at, at, DOUBLE_FACTOR));
	}

	function endDrag() {
		drag = null;
		band.hidden = true;
	}

	/** @param {number} a @param {number} b */
	function showBand(a, b) {
		const w = width();
		const lo = clamp(Math.min(a, b), 0, w);
		const hi = clamp(Math.max(a, b), 0, w);
		setStyle(band, { left: `${lo}px`, width: `${hi - lo}px` });
		band.hidden = false;
	}

	function startPinch() {
		const [a, b] = [...fingers.values()];
		pinch = { win: win(), at: (a.x + b.x) / 2 / width(), apart: Math.max(Math.hypot(a.x - b.x, a.y - b.y), 1) };
		pinched = true;
		press = null;
		tap = null;
	}

	area.addEventListener('pointerdown', (e) => {
		kind = e.pointerType;
		if (onButton(e)) return;
		if (e.pointerType === 'touch') {
			fingers.set(e.pointerId, { x: xOf(e), y: e.clientY });
			if (fingers.size === 2) startPinch();
			else if (fingers.size === 1) press = { id: e.pointerId, x: xOf(e), y: e.clientY, t: e.timeStamp, moved: false };
			return;
		}
		if (e.button !== 0) return;
		endDrag();
		drag = { id: e.pointerId, x0: xOf(e), on: false, held: false };
		// Its moves and its release, out of the chart too, are the chart's until it is let go.
		try {
			area.setPointerCapture(e.pointerId);
		} catch {}
	});

	area.addEventListener('pointermove', (e) => {
		if (e.pointerType === 'touch') {
			const f = fingers.get(e.pointerId);
			if (!f) return;
			f.x = xOf(e);
			f.y = e.clientY;
			if (press && press.id === e.pointerId && Math.hypot(f.x - press.x, f.y - press.y) > TAP_PX) press.moved = true;
			if (pinch && fingers.size >= 2) {
				const [a, b] = [...fingers.values()];
				set(zoomMoved(pinch.win, pinch.at, (a.x + b.x) / 2 / width(), Math.hypot(a.x - b.x, a.y - b.y) / pinch.apart));
			}
			return;
		}
		if (!drag || e.pointerId !== drag.id) return;
		// Let go where the chart didn't hear it.
		if (e.buttons === 0) return endDrag();
		const x = xOf(e);
		if (!drag.on && Math.abs(x - drag.x0) < DRAG_PX) return;
		drag.on = true;
		showBand(drag.x0, x);
	});

	/** A finger lifted (`up`) or taken by the browser: a pinch ends with fewer than two; a tap, a second within reach, comes closer. @param {PointerEvent} e @param {boolean} up */
	function lifted(e, up) {
		fingers.delete(e.pointerId);
		if (pinched) {
			if (fingers.size < 2) pinch = null;
			if (fingers.size === 0) pinched = false;
			return;
		}
		const p = press;
		press = null;
		if (!up || !p || p.id !== e.pointerId || p.moved || e.timeStamp - p.t > TAP_MS) {
			tap = null;
			return;
		}
		if (tap && p.t - tap.t <= TAP_MS && Math.abs(p.x - tap.x) <= DOUBLE_TAP_PX) {
			tap = null;
			closer(p.x);
		} else tap = { x: p.x, t: e.timeStamp };
	}

	area.addEventListener('pointerup', (e) => {
		if (e.pointerType === 'touch') return lifted(e, true);
		if (!drag || e.pointerId !== drag.id) return;
		const { x0, on } = drag;
		const x = xOf(e);
		endDrag();
		// Let go back where it started: no selection after all.
		if (on && Math.abs(x - x0) >= DRAG_PX) set(zoomSelected(win(), x0 / width(), x / width()));
	});
	area.addEventListener('pointercancel', (e) => {
		if (e.pointerType === 'touch') lifted(e, false);
		else if (drag && e.pointerId === drag.id) endDrag();
	});
	area.addEventListener('gotpointercapture', (e) => {
		if (drag && e.pointerId === drag.id) drag.held = true;
	});
	area.addEventListener('lostpointercapture', (e) => {
		if (drag && e.pointerId === drag.id && drag.held) endDrag();
	});

	area.addEventListener('dblclick', (e) => {
		// A double tap is the fingers' own, above.
		if (kind === 'touch' || onButton(e)) return;
		e.preventDefault();
		closer(xOf(e));
	});

	// Not passive: Ctrl+wheel would otherwise zoom the whole page, a sideways one go back a page.
	area.addEventListener(
		'wheel',
		(e) => {
			const unit = e.deltaMode === 1 ? WHEEL_LINE_PX : e.deltaMode === 2 ? area.clientHeight : 1;
			if (e.ctrlKey) {
				e.preventDefault();
				const at = xOf(e) / width();
				const px = clamp(e.deltaY * unit, -WHEEL_MOST_PX, WHEEL_MOST_PX);
				set(zoomMoved(win(), at, at, Math.exp(-px * WHEEL_ZOOM_PER_PX)));
				return;
			}
			const sideways = Math.abs(e.deltaX) > Math.abs(e.deltaY) ? e.deltaX : e.shiftKey ? e.deltaY : 0;
			// A plain wheel, or a sideways one over a chart shown whole, is the page's.
			if (!sideways || !isZoomed(win())) return;
			e.preventDefault();
			const px = clamp(sideways * unit, -WHEEL_MOST_PX, WHEEL_MOST_PX);
			set(zoomMoved(win(), 0.5, 0.5 - px / width(), 1));
		},
		{ passive: false },
	);

	// Safari's trackpad pinch comes as gestures of its own, not as a Ctrl+wheel; on a touch screen the
	// fingers above have it. Its own zoom of the page is kept off the chart either way.
	area.addEventListener('gesturestart', (e) => {
		e.preventDefault();
		if (!fingers.size) pinch = { win: win(), at: xOf(/** @type {any} */ (e)) / width(), apart: 1 };
	});
	area.addEventListener('gesturechange', (e) => {
		e.preventDefault();
		const scale = /** @type {any} */ (e).scale;
		if (pinch && !fingers.size && typeof scale === 'number') set(zoomMoved(pinch.win, pinch.at, pinch.at, scale));
	});
	area.addEventListener('gestureend', (e) => {
		e.preventDefault();
		if (!fingers.size) pinch = null;
	});

	reset.addEventListener('click', () => {
		const had = document.activeElement === reset;
		set([0, 1]);
		// Hidden now: the focus to what is next to it rather than to nothing.
		if (had) after().focus({ preventScroll: true });
	});

	return {
		win,
		/** Where the pointer or a finger reads a value (CSS px from the left), or null while a selection or a pinch goes on or it is on Reset zoom. @param {PointerEvent} e */
		reading(e) {
			return (drag && drag.on) || pinch || pinched || onButton(e) ? null : xOf(e);
		},
		/** How much of the time axis's right end Reset zoom takes (CSS px): none while it is hidden. */
		room() {
			return reset.offsetWidth;
		},
		/** All of the range again, drawn so: another range picked. */
		reset() {
			const was = isZoomed(win());
			kept.range = '';
			kept.win = [0, 1];
			win();
			if (was) changed();
		},
	};
}
