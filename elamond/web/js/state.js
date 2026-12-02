// The page's own state, kept in the browser: which tab, the theme, what is folded. Never the token
// (the service keeps that in a cookie the page can't read), never anything of the computer's.

const PREFIX = 'elamon.';

/**
 * What the browser's storage refused to keep (a private window, a policy), read before it: a pick
 * still holds until the page is left (G174). Only that: what the storage took is read from it, so
 * a pick made in another tab shows here too (G193).
 * @type {Map<string, any>}
 */
const kept = new Map();

/** @param {string} key @param {any} fallback */
export function load(key, fallback) {
	if (kept.has(key)) {
		const v = kept.get(key);
		return v === undefined ? fallback : v;
	}
	try {
		const raw = localStorage.getItem(PREFIX + key);
		return raw == null ? fallback : JSON.parse(raw);
	} catch {
		return fallback;
	}
}

/** @param {string} key @param {any} value */
export function save(key, value) {
	try {
		if (value === undefined) localStorage.removeItem(PREFIX + key);
		else localStorage.setItem(PREFIX + key, JSON.stringify(value));
		kept.delete(key);
	} catch {
		// Private windows may refuse; the page works without.
		kept.set(key, value);
	}
}
