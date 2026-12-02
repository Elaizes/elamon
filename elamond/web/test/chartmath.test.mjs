import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import {
	chartX, timeAtX, nearestIndex, nearestShown, firstVisibleIndex, lastVisibleIndex, niceCeiling, niceBinary, chartScale, chartRange, timeTicks, axisLabels, tooltipLeft,
	ZOOM_LEAST, ZOOM_WHOLE, zoomMoved, zoomSelected, zoomShown, isZoomed,
} from '../js/chartmath.js';

test('moments and x', () => {
	assert.equal(chartX(100, 100, 50, 200), 200);
	assert.equal(chartX(50, 100, 50, 200), 0);
	assert.equal(timeAtX(100, 100, 50, 200), 75);
});

test('nearest and first visible points', () => {
	const t = [0, 10, 20, 30];
	assert.equal(nearestIndex(t, 14), 1);
	assert.equal(nearestIndex(t, 16), 2);
	assert.equal(nearestIndex(t, 99), 3);
	assert.equal(nearestIndex([], 5), -1);
	assert.equal(firstVisibleIndex(t, 15), 1);
	assert.equal(firstVisibleIndex(t, -5), 0);
	// Read where the chart shows: from 12 to 28 the nearest to 27 is 30, past its edge, so 20.
	assert.equal(nearestShown(t, 27, 12, 28), 2);
	assert.equal(nearestShown(t, 13, 12, 28), 2);
	assert.equal(nearestShown(t, 12, 10, 28), 1);
	assert.equal(nearestShown(t, 28, 12, 30), 3);
	// None shown: a gap wider than the part zoomed in, or no points.
	assert.equal(nearestShown(t, 13, 12, 18), -1);
	assert.equal(nearestShown([], 13, 0, 99), -1);
	assert.equal(nearestShown(t, 99, 0, 99), 3);
});

test('round scales', () => {
	assert.equal(niceCeiling(7), 10);
	assert.equal(niceCeiling(1.7), 2);
	assert.equal(niceCeiling(2.2), 2.5);
	assert.equal(niceCeiling(0), 1);
	assert.equal(niceBinary(700_000), 1_048_576);
	assert.equal(chartScale(50, 100, 1, false), 100);
	assert.equal(chartScale(80, null, 1, false), 100);
	assert.equal(chartScale(0, null, 65536, true), 65536);
	assert.equal(chartScale(0, 0, 1, false), 1);
});

test('time ticks at round moments, no more than asked', () => {
	process.env.TZ = 'UTC';
	const start = Date.UTC(2026, 10, 19, 10, 3);
	const end = start + 3_600_000;
	const ticks = timeTicks(start, end, 6);
	assert.equal(ticks.unit, 'time');
	assert.deepEqual(ticks.times.map((t) => new Date(t).getUTCMinutes()), [10, 20, 30, 40, 50, 0]);
	const week = timeTicks(Date.UTC(2026, 10, 1), Date.UTC(2026, 10, 30), 5);
	assert.equal(week.unit, 'day');
	assert.ok(week.times.every((t) => new Date(t).getUTCDay() === 1));
	assert.deepEqual(timeTicks(5, 5, 4).times, []);
	assert.deepEqual(timeTicks(0, 10, 0).times, []);
});

test('round hours across a change of the clocks', () => {
	// G178: in a zone that sets its clocks back, a day's labels every three hours stay on 0, 3, 6…
	process.env.TZ = 'America/New_York';
	try {
		const start = new Date(2026, 9, 31, 20, 30).getTime();
		const ticks = timeTicks(start, start + 24 * 3_600_000, 8);
		assert.equal(ticks.unit, 'time');
		assert.deepEqual(ticks.times.map((t) => new Date(t).getHours()), [21, 0, 3, 6, 9, 12, 15, 18]);
		const spring = new Date(2026, 2, 7, 20, 30).getTime();
		// A day an hour short: 24 hours from 20:30 end at 21:30.
		assert.deepEqual(timeTicks(spring, spring + 24 * 3_600_000, 9).times.map((t) => new Date(t).getHours()), [21, 0, 3, 6, 9, 12, 15, 18, 21]);
	} finally {
		process.env.TZ = 'UTC';
	}
});

test('axis labels that would touch are left out', () => {
	assert.deepEqual(axisLabels([10, 20, 100], [30, 30, 30], 200, 4), [[0, 0], [2, 85]]);
	assert.equal(tooltipLeft(5, 40, 200), 0);
	assert.equal(tooltipLeft(199, 40, 200), 160);
});

test('zoom: moved, selected, shown and the points drawn, as the app has them (fixtures/zoom.json)', () => {
	const fx = JSON.parse(readFileSync(new URL('../../fixtures/zoom.json', import.meta.url), 'utf8'));
	assert.equal(ZOOM_LEAST, fx.least);
	assert.equal(ZOOM_WHOLE, fx.whole);
	const near = (got, want, what) => {
		assert.equal(got.length, 2, what);
		for (let i = 0; i < 2; i++) assert.ok(Math.abs(got[i] - want[i]) <= 1e-9, `${what}: ${JSON.stringify(got)}, not ${JSON.stringify(want)}`);
	};
	for (const c of fx.moved) near(zoomMoved(c.window, c.from, c.to, c.factor), c.gives, `moved ${JSON.stringify(c)}`);
	for (const c of fx.selected) near(zoomSelected(c.window, c.a, c.b), c.gives, `selected ${JSON.stringify(c)}`);
	for (const c of fx.shown) assert.deepEqual(zoomShown(c.window, c.start, c.end), c.gives, `shown ${JSON.stringify(c)}`);
	for (const c of fx.visible) {
		assert.equal(firstVisibleIndex(c.times, c.start), c.first, `first ${JSON.stringify(c)}`);
		assert.equal(lastVisibleIndex(c.times, c.end), c.last, `last ${JSON.stringify(c)}`);
	}
	// What the fixture's numbers leave out: no number at all, and whether it is zoomed.
	assert.deepEqual(zoomMoved([0.25, 0.75], NaN, 0.5, 2), [0.25, 0.75]);
	assert.deepEqual(zoomMoved([0.25, 0.75], 0.5, Infinity, 2), [0.25, 0.75]);
	assert.deepEqual(zoomMoved([0.25, 0.75], 0.5, 0.5, NaN), [0.25, 0.75]);
	assert.equal(isZoomed([0, 1]), false);
	assert.equal(isZoomed(zoomMoved([0, 1], 0.5, 0.5, 2)), true);
	assert.equal(isZoomed(zoomMoved([0.4, 0.6], 0.5, 0.5, 0.1)), false);
	assert.equal(isZoomed(zoomMoved([0, 1], 0.5, 0.2, 1)), false);
});

test('a chart from its bottom to its top, as the app has it (fixtures/chart-range.json)', () => {
	// G181: `min` the bottom; without it 0, or the least of the data under 0 with headroom.
	const cases = JSON.parse(readFileSync(new URL('../../fixtures/chart-range.json', import.meta.url), 'utf8'));
	for (const c of cases) {
		const r = chartRange(c.data[0], c.data[1], c.min, c.max, c.floor, c.binary);
		assert.deepEqual([r.bottom, r.top], c.range, JSON.stringify(c));
	}
});
