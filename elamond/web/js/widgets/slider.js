// `slider`: a number in an action's range, on its step, sent when let go. With no value in its
// settings it shows none (—), and stays where it was last moved to.
import { h, setText } from '../dom.js';
import { card, captionLine, stateUsable, numberOf, captionOf } from './common.js';
import { snap, asNumber } from '../actions.js';
import { S } from '../strings.js';
import * as F from '../format.js';

/** @param {import('./common.js').Widget} w @param {import('./common.js').Env} env @returns {import('./common.js').Instance} */
export function create(w, env) {
	const action = env.action(w.action);
	const param = action ? (action.params || []).find((p) => p.id === w.param) : undefined;
	const min = param && typeof param.min === 'number' ? param.min : 0;
	const max = Math.max(param && typeof param.max === 'number' ? param.max : 100, min + 1);
	const step = param && param.step && param.step > 0 ? param.step : null;
	const label = w.label || (action && action.name) || '';
	const value = h('span', { class: 'slider-value' });
	const { el, body } = card(w, env, { title: label, trailing: value });
	const cap = captionLine();
	const input = h('input', { type: 'range', min: String(min), max: String(max), step: step ? String(step) : 'any', 'aria-label': label });
	body.append(cap.el, input);
	/** @type {import('./common.js').WidgetState | undefined} */
	let last;
	let dragging = false;
	let running = false;
	/** @param {number} v */
	const words = (v) => F.withUnit(F.round(v, step == null || step % 1 === 0 ? 0 : 1), param ? param.unit : null);
	const show = () => {
		const n = numberOf(last);
		// Disabled only where it can't be used; while it runs, said so, the focus and the arrows left
		// on it (G175), and what it is moved to meanwhile is sent once it is done.
		input.disabled = !action || !param || !env.controlOn || !stateUsable(last);
		// No reading (none yet, or the connection went): no value shown, nor a track filled to one.
		const unknown = n == null && input.disabled;
		if (!dragging && n != null) input.value = String(n);
		else if (unknown) input.value = String(min);
		const shown = dragging ? words(Number(input.value)) : n != null ? words(n) : F.DASH;
		setText(value, shown);
		input.setAttribute('aria-valuetext', shown);
		input.classList.toggle('empty', unknown);
		input.setAttribute('aria-disabled', String(running));
		cap.set(captionOf(w, last));
	};
	input.addEventListener('input', () => {
		dragging = true;
		if (param) setText(value, words(snap(Number(input.value), param)));
	});
	/** A value moved to while the one before was being set: set after it. @type {number | null} */
	let next = null;
	input.addEventListener('change', async () => {
		dragging = false;
		if (!action || !param || !w.param) return show();
		let v = asNumber(snap(Number(input.value), param), param);
		input.value = String(v);
		if (running) {
			next = v;
			return;
		}
		running = true;
		show();
		for (;;) {
			await env.run(action, { ...(w.params || {}), [w.param]: v }, w, label + S.panels.separator + words(v));
			if (next == null || next === v) break;
			v = next;
			next = null;
		}
		next = null;
		running = false;
		show();
	});
	show();
	return {
		el,
		update(s) {
			last = s;
			show();
		},
		clear() {
			last = undefined;
			show();
		},
	};
}
