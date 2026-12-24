#!/usr/bin/env python3
"""The page in a headless Chromium, driven by Playwright, against the throwaway elamond browser.sh
starts: each scenario is a function below, run in this order (pair first, as the others use the
browser it pairs). Elements are found as a person finds them, by the words the page shows
(strings.js) and their ARIA roles. Each scenario asserts what the page shows and, where it says so,
what the service answers the page's own fetch or what is on disk.

A scenario fails on any console error or page error it doesn't expect: those it does (a 401 before
pairing, a save the service refuses) are named with it, by status and path.

From browser.sh, which sets BROWSER_BASE (https://127.0.0.1:PORT), BROWSER_WORK (its work folder:
cfg/, data/), BROWSER_ELAMOND (elamond with the test's settings and data) and BROWSER_SHOT_DIR
(the screenshots). Arguments: the scenarios to run (pair always runs first); none for all of them.
Exit 1 when any fails.
"""

import json
import math
import os
import re
import subprocess
import sys
import threading
import time
import traceback
from pathlib import Path
from urllib.parse import urlsplit

from playwright.sync_api import expect, sync_playwright

BASE = os.environ['BROWSER_BASE']
WORK = Path(os.environ['BROWSER_WORK'])
ELAMOND = os.environ['BROWSER_ELAMOND']
SHOTS = Path(os.environ.get('BROWSER_SHOT_DIR') or WORK / 'shots')
CFG = WORK / 'cfg'
STATE = WORK / 'owner-state.json'

# The longest any one thing is waited for, in milliseconds.
WAIT_MS = 15_000
expect.set_options(timeout=WAIT_MS)

WIDE = {'width': 1366, 'height': 900}
PHONE = {'width': 390, 'height': 844}
# Every widget type the page draws, as panels.js asks for them.
WIDGETS = 'value,gauge,meter,status,graph,list,bars,table,button,toggle,select,slider,text,group,media,timeline,log'
DASH = '—'
ROLE = 'This browser’s role on the computer: {}'


class Failure(AssertionError):
	pass


def check(cond, message):
	if not cond:
		raise Failure(message)


def until(page, cond, what, timeout_ms=WAIT_MS):
	"""Waits for `cond()`, asked in Python every 100 ms meanwhile Playwright takes in the page's events."""
	deadline = time.monotonic() + timeout_ms / 1000
	while True:
		value = cond()
		if value:
			return value
		if time.monotonic() > deadline:
			raise Failure(f'timed out after {timeout_ms} ms waiting for {what}')
		page.wait_for_timeout(100)


def wheel_until(page, at, cond, what):
	"""The wheel turned over `at` (x, y) a step at a time until `cond()`: a page still drawing may be
	too short to scroll as far as wanted at the first turn (E29, E31)."""
	page.mouse.move(*at)
	deadline = time.monotonic() + WAIT_MS / 1000
	while not cond():
		if time.monotonic() > deadline:
			raise Failure(f'timed out after {WAIT_MS} ms scrolling for {what}')
		page.mouse.wheel(0, 400)
		page.wait_for_timeout(100)


# The page's own fetch: same origin, its cookie, `Elamon-Client` as api.js says it.
FETCH = """async ([path, method, body]) => {
	const { CLIENT } = await import('/web/js/api.js');
	const init = { method, credentials: 'same-origin', cache: 'no-store', headers: { 'Elamon-Client': CLIENT, Accept: 'application/json' } };
	if (body !== null) {
		init.headers['Content-Type'] = 'application/json';
		init.body = JSON.stringify(body);
	}
	const r = await fetch(path, init);
	const text = await r.text();
	let json = null;
	try { json = JSON.parse(text); } catch {}
	return { status: r.status, json, text };
}"""


def fetch(page, path, method='GET', body=None):
	return page.evaluate(FETCH, [path, method, body])


def api(page, path, method='GET', body=None):
	r = fetch(page, path, method, body)
	check(200 <= r['status'] < 300, f'{method} {path}: {r["status"]} {r["text"][:300]}')
	return r['json']


def ui(page):
	return api(page, f'/api/v1/ui?widgets={WIDGETS}')


def is_cookie(c):
	"""Whether a cookie is the service's: `__Host-elamon`, or since it is named per service `__Host-elamon-<id>`."""
	return c['name'] == '__Host-elamon' or c['name'].startswith('__Host-elamon-')


def colon(fp):
	return ':'.join(fp[i:i + 2] for i in range(0, len(fp), 2)).upper()


def shot(page, name, full=True):
	SHOTS.mkdir(parents=True, exist_ok=True)
	# Transitions finished: a gauge as it ends up, not on its way there.
	page.screenshot(path=str(SHOTS / f'{name}.png'), full_page=full, animations='disabled')


def elamond(*args, timeout=30):
	"""Runs elamond with the test's settings and data, as the person at the computer would."""
	r = subprocess.run([ELAMOND, *args], capture_output=True, text=True, timeout=timeout, stdin=subprocess.DEVNULL)
	check(r.returncode == 0, f'elamond {" ".join(args)} exited {r.returncode}: {r.stdout}{r.stderr}')
	return r.stdout


class Pairing:
	"""`elamond pair` in the background: its code and the certificate it prints."""

	def __init__(self, *args):
		self.log = WORK / f'pair-{time.monotonic_ns()}.log'
		self.out = open(self.log, 'w')
		self.proc = subprocess.Popen([ELAMOND, 'pair', *args], stdout=self.out, stderr=subprocess.STDOUT, stdin=subprocess.DEVNULL)
		deadline = time.monotonic() + WAIT_MS / 1000
		while True:
			text = self.log.read_text(errors='replace')
			code = re.search(r'^\s+(\d{3}) (\d{3})\s*$', text, re.M)
			cert = re.search(r'^\s+Certificate:\s+(.+?)\s*$', text, re.M)
			if code and cert:
				self.code = code.group(1) + code.group(2)
				self.certificate = cert.group(1)
				return
			if self.proc.poll() is not None or time.monotonic() > deadline:
				self.stop()
				raise Failure(f'elamond pair printed no code: {text}')
			time.sleep(0.1)

	def wait(self, timeout=WAIT_MS / 1000):
		try:
			return self.proc.wait(timeout=timeout)
		except subprocess.TimeoutExpired:
			return None

	def stop(self):
		# Its own process, by the handle that started it: stopping withdraws the code.
		if self.proc.poll() is None:
			self.proc.terminate()
			try:
				self.proc.wait(timeout=10)
			except subprocess.TimeoutExpired:
				self.proc.kill()
				self.proc.wait()
		self.out.close()


class Watch:
	"""What the pages of a context say went wrong (console errors, uncaught errors) and every URL
	they asked for. `allow`: (status, path pattern) of the failed requests the scenario expects."""

	def __init__(self, context, allow):
		self.allow = [(status, re.compile(path)) for status, path in allow]
		self.errors = []
		self.urls = []
		self.pages = []
		context.on('page', self.attach)
		context.on('request', lambda r: self.urls.append(r.url))

	def attach(self, page):
		self.pages.append(page)
		page.on('console', lambda m: m.type == 'error' and self.errors.append(('console', m.text, (m.location or {}).get('url', ''))))
		page.on('pageerror', lambda e: self.errors.append(('pageerror', f'{e.name}: {e.message}', page.url)))

	def expected(self, text, url):
		m = re.search(r'status of (\d+)', text)
		path = urlsplit(url).path
		return bool(m) and any(int(m.group(1)) == status and pattern.search(path) for status, pattern in self.allow)

	def unexpected(self):
		return [f'{kind}: {text} ({url})' for kind, text, url in self.errors if not (kind == 'console' and self.expected(text, url))]


class Run:
	"""What the scenarios share: the browser, the hello of the service, the owner browser's cookie
	(STATE) and its profile; and each scenario's own contexts, closed after it."""

	def __init__(self, browser):
		self.browser = browser
		self.hello = None
		self.profile = None
		self.contexts = []

	def page(self, state=True, allow=(), viewport=WIDE, **kw):
		"""A page in a fresh context: with the owner browser's cookie (`state`), or none."""
		ctx = self.browser.new_context(ignore_https_errors=True, storage_state=str(STATE) if state else None, viewport=viewport, **kw)
		watch = Watch(ctx, allow)
		self.contexts.append((ctx, watch))
		page = ctx.new_page()
		page.watch = watch
		return page

	def finish(self, failed, name):
		"""Closes this scenario's contexts; what went wrong in them; a screenshot of each page if it failed."""
		problems = []
		for i, (ctx, watch) in enumerate(self.contexts):
			if failed:
				for j, page in enumerate(watch.pages):
					try:
						shot(page, f'FAIL-{name}-{i}{j}')
					except Exception:
						pass
			problems += watch.unexpected()
			ctx.close()
		self.contexts = []
		return problems


# ---------------------------------------------------------------------------------------- scenarios

def test_pair(T):
	"""The code of `elamond pair --role owner` typed into the page; the certificate shown is hello's;
	the token stays in an HttpOnly cookie no script, address or storage of the page holds."""
	pairing = Pairing('--yes', '--role', 'owner')
	try:
		page = T.page(state=False, allow=[(401, r'^/api/v1/ui$')])
		page.goto(BASE + '/')
		expect(page.get_by_role('heading', name='Pair this browser')).to_be_visible()
		T.hello = api(page, '/api/v1/hello')
		fp = T.hello.get('fingerprint') or ''
		check(re.fullmatch(r'[0-9a-f]{64}', fp), f'hello has no fingerprint: {T.hello}')
		check(T.hello.get('name') == 'Test computer', f'hello names another computer: {T.hello}')
		cert = page.get_by_role('region', name='This computer’s certificate')
		expect(cert).to_contain_text(colon(fp))
		# As `elamond pair` printed it, and so as the person compares it.
		expect(cert).to_contain_text(f'As elamond pair prints it: {pairing.certificate}')
		check(pairing.certificate.replace(' ', '').lower() == fp[:32], f'elamond pair printed {pairing.certificate}, hello says {fp}')
		shot(page, '01-pairing')

		page.get_by_label('Code from the computer').fill(pairing.code)
		with page.expect_response(lambda r: urlsplit(r.url).path == '/api/v1/pair') as answer:
			page.get_by_role('button', name='Pair', exact=True).click()
		check(answer.value.status == 200, f'pairing answered {answer.value.status}: {answer.value.text()}')
		body = answer.value.text()
		check('token' not in json.loads(body), f'pairing a browser answered a token in its body: {body}')
		expect(page.get_by_role('tablist', name='Dashboards')).to_be_visible()
		expect(page.get_by_role('tab', name='Overview')).to_be_visible()
		expect(page.get_by_label(ROLE.format('Owner'))).to_be_visible()
		check(pairing.wait() == 0, f'elamond pair did not end well: {pairing.log.read_text()}')

		cookies = [c for c in page.context.cookies() if is_cookie(c)]
		check(len(cookies) == 1, f'not one cookie of the service\'s: {page.context.cookies()}')
		c = cookies[0]
		# Named for the service (`__Host-elamon-<its id's first 8>`), or by the name before.
		check(c['name'] in ('__Host-elamon', f'__Host-elamon-{T.hello["id"][:8]}'), f'the cookie is named {c["name"]}, the service is {T.hello["id"]}')
		check(c['httpOnly'] and c['secure'] and c['sameSite'] == 'Strict' and c['path'] == '/', f'the cookie is not HttpOnly, Secure, SameSite=Strict on /: {c}')
		token = c['value']
		check(len(token) >= 16, 'the cookie holds no token')
		check(token not in body, 'the pairing answer holds the token')
		seen = page.evaluate('document.cookie')
		check(token not in seen and c['name'] not in seen, f'the page\'s script sees the cookie: {seen!r}')
		stored = page.evaluate('JSON.stringify({ local: { ...localStorage }, session: { ...sessionStorage } })')
		check(token not in stored, f'the token is in the page\'s storage: {stored}')
		check(not any(token in u for u in page.watch.urls), 'the token is in a request\'s address')

		u = ui(page)
		check(u['role'] == 'owner', f'the browser paired as {u["role"]}, not owner')
		check('admin' in u['service']['features'] and 'editor' in u['service']['features'], f'no admin or editor in features: {u["service"]["features"]}')
		T.profile = u['profile']['id']
		clients = api(page, '/api/v1/admin/clients')['clients']
		me = [x for x in clients if x.get('you')]
		check(len(me) == 1 and me[0]['kind'] == 'web' and me[0]['app'].startswith('web/'), f'the service doesn\'t list this browser as kind web: {clients}')
		shot(page, '02-paired')
		page.context.storage_state(path=str(STATE))
	finally:
		pairing.stop()


STREAMS = re.compile(r'/api/v1/stream\?')
NUMBERS = "() => (document.querySelector('main').innerText.match(/\\d+(?:[.,]\\d+)?/g) || []).join(' ')"
HIDE = """() => {
	Object.defineProperty(document, 'hidden', { configurable: true, get: () => true });
	Object.defineProperty(document, 'visibilityState', { configurable: true, get: () => 'hidden' });
	document.dispatchEvent(new Event('visibilitychange'));
}"""
SHOW = """() => {
	delete document.hidden;
	delete document.visibilityState;
	document.dispatchEvent(new Event('visibilitychange'));
}"""


class Streams:
	"""The page's requests of `GET /api/v1/stream`: those open now, how many were made, and the
	changes told to an open one (`POST /api/v1/stream/{id}`)."""

	def __init__(self, page):
		self.open = set()
		self.made = 0
		self.moves = 0
		page.on('request', self.request)
		page.on('requestfinished', self.end)
		page.on('requestfailed', self.end)

	def request(self, r):
		if STREAMS.search(r.url):
			self.open.add(r)
			self.made += 1
		elif r.method == 'POST' and re.search(r'/api/v1/stream/[^/?]+$', r.url):
			self.moves += 1

	def end(self, r):
		self.open.discard(r)


def test_blocked(T):
	"""A content blocker stopping one of the page's files by its name (EasyPrivacy stopped
	`/fingerprint.js` in 0.11.0): the browser runs none of the modules, and the page says why
	instead of staying blank."""
	page = T.page(state=False)
	page.route('**/web/js/cert.js', lambda route: route.abort('blockedbyclient'))
	page.goto(BASE + '/')
	alert = page.get_by_role('alert')
	expect(alert).to_contain_text("Part of the page didn't load")
	expect(alert).to_contain_text('content blocker')
	shot(page, '00-blocked')
	# The browser's own line about the stopped file is what this scenario wants.
	page.watch.errors = [e for e in page.watch.errors if 'ERR_BLOCKED_BY_CLIENT' not in e[1]]


def test_panels(T):
	"""The overview live: its numbers change; one stream for every tab, closed while the page is
	hidden; light, dark and a phone's width."""
	page = T.page(color_scheme='light')
	streams = Streams(page)
	page.goto(BASE + '/#/tab/overview')
	cpu = page.get_by_role('meter', name='CPU')
	expect(cpu).to_have_attribute('aria-valuetext', re.compile(r'\d'))
	expect(page.get_by_role('meter', name='Memory')).to_have_attribute('aria-valuetext', re.compile(r'\d'))
	first = page.evaluate(NUMBERS)
	page.wait_for_function(f'(t) => ({NUMBERS})() !== t', arg=first, timeout=WAIT_MS)
	until(page, lambda: len(streams.open) == 1, 'one open stream')
	shot(page, '03-overview-wide-light')
	light = page.evaluate('getComputedStyle(document.body).backgroundColor')

	# Other tabs: the same stream, told to send another dashboard.
	for tab, sign in [('Control', page.get_by_role('button', name='Greet', exact=True)), ('Sensors', page.get_by_role('region', name='Sensors')), ('Overview', cpu)]:
		page.get_by_role('tab', name=tab).click()
		expect(page.get_by_role('tab', name=tab)).to_have_attribute('aria-selected', 'true')
		expect(sign).to_be_visible()
		check(len(streams.open) <= 1, f'{len(streams.open)} streams open on {tab}')
	expect(cpu).to_have_attribute('aria-valuetext', re.compile(r'\d'))
	until(page, lambda: streams.moves >= 3, 'the stream told of each tab')
	check(streams.made == 1 and len(streams.open) == 1, f'switching tabs opened {streams.made} streams ({len(streams.open)} open), not one kept')

	# Hidden: no stream, and no stale numbers.
	page.evaluate(HIDE)
	until(page, lambda: not streams.open, 'the stream to close while the page is hidden', 5000)
	expect(cpu).to_have_attribute('aria-valuetext', DASH)
	page.evaluate(SHOW)
	until(page, lambda: len(streams.open) == 1, 'a stream once the page shows again', 5000)
	expect(cpu).to_have_attribute('aria-valuetext', re.compile(r'\d'))
	check(streams.made == 2, f'{streams.made} streams made: one, then one more after showing again')

	page.emulate_media(color_scheme='dark')
	until(page, lambda: page.evaluate('getComputedStyle(document.body).backgroundColor') != light, 'the dark theme')
	shot(page, '04-overview-wide-dark')

	phone = T.page(viewport=PHONE, is_mobile=True, has_touch=True, device_scale_factor=2, color_scheme='light')
	phone.goto(BASE + '/#/tab/overview')
	expect(phone.get_by_role('meter', name='CPU')).to_have_attribute('aria-valuetext', re.compile(r'\d'))
	width = phone.evaluate('[document.documentElement.scrollWidth, document.documentElement.clientWidth]')
	check(width[0] <= width[1] + 1, f'the page is wider than a phone: {width[0]} px in {width[1]}')
	shot(phone, '05-overview-phone')


THEME = 'document.documentElement.dataset.theme'
BG = 'getComputedStyle(document.body).backgroundColor'


def test_theme(T):
	"""The theme menu: Light, Dark or Black for this browser, over its profile; kept across a reload
	and in place before the page has asked the computer anything (no other theme flashes first).
	Without a choice (and with 0.11.2's `auto`), the profile's: here `system`, the browser's own."""
	page = T.page(color_scheme='light')
	page.goto(BASE + '/#/tab/overview')
	expect(page.get_by_role('tablist', name='Dashboards')).to_be_visible()
	check(page.evaluate(THEME) == 'light', f'a light system shows {page.evaluate(THEME)}')
	button = page.get_by_role('button', name=re.compile('^Theme: '))
	expect(button).to_have_attribute('aria-label', 'Theme: Light')
	button.click()
	items = page.get_by_role('menuitemradio')
	expect(items).to_have_count(3)
	expect(page.get_by_role('menuitemradio', name='Light')).to_have_attribute('aria-checked', 'true')
	page.get_by_role('menuitemradio', name='Black').click()
	until(page, lambda: page.evaluate(THEME) == 'black', 'the black theme')
	check(page.evaluate(BG) == 'rgb(0, 0, 0)', f'black, but the page is {page.evaluate(BG)}')
	expect(button).to_have_attribute('aria-label', 'Theme: Black')
	check(page.evaluate("document.querySelector('meta[name=\"theme-color\"]').content") == '#000000', 'theme-color is not the black theme\'s')
	shot(page, '04-theme-black', full=False)

	# A reload: black before the computer is asked anything, and after.
	held = []
	page.route(re.compile(r'/api/v1/hello'), lambda r: held.append(r))
	page.reload()
	until(page, lambda: held, 'the page asking for hello')
	check(page.evaluate(THEME) == 'black', f'before the computer answers, the page is {page.evaluate(THEME)}')
	for r in held:
		r.continue_()
	page.unroute(re.compile(r'/api/v1/hello'))
	expect(page.get_by_role('tablist', name='Dashboards')).to_be_visible()
	check(page.evaluate(THEME) == 'black', 'the choice is gone after a reload')

	# What 0.11.2 kept is no choice: the profile's (system), following the browser.
	page.evaluate("localStorage.setItem('elamon.theme', JSON.stringify('auto'))")
	page.reload()
	expect(page.get_by_role('tablist', name='Dashboards')).to_be_visible()
	until(page, lambda: page.evaluate(THEME) == 'light', 'the profile\'s theme again')
	page.emulate_media(color_scheme='dark')
	until(page, lambda: page.evaluate(THEME) == 'dark', 'the system\'s dark theme')
	page.get_by_role('button', name='Theme: Dark').click()
	expect(page.get_by_role('menuitemradio', name='Dark')).to_have_attribute('aria-checked', 'true')
	page.keyboard.press('Escape')
	expect(page.get_by_role('menuitemradio', name='Dark')).to_be_hidden()

	# The browser's storage refused (a private window, a policy): a pick holds while the page is
	# open, and the side bar folds and opens again (G174).
	blocked = T.page(color_scheme='light')
	blocked.add_init_script("Object.defineProperty(window, 'localStorage', { get() { throw new DOMException('refused', 'SecurityError'); } })")
	blocked.goto(BASE + '/#/tab/overview')
	expect(blocked.get_by_role('tablist', name='Dashboards')).to_be_visible()
	blocked.get_by_role('button', name=re.compile('^Theme: ')).click()
	blocked.get_by_role('menuitemradio', name='Black').click()
	until(blocked, lambda: blocked.evaluate(THEME) == 'black', 'the black theme without storage')
	blocked.get_by_role('button', name='Fold the side bar to its icons').click()
	until(blocked, lambda: blocked.evaluate('document.documentElement.dataset.side') == 'rail', 'the side bar folded without storage')
	blocked.get_by_role('button', name='Open the side bar out').click()
	until(blocked, lambda: blocked.evaluate('document.documentElement.dataset.side') == 'open', 'the side bar open again without storage')


# The frame as drawn: the side bar's right edge (0 without one), the outermost cards of the dashboard
# (its own, not a group's), the window's width, the grid's columns, a card's padding, the page's box
# and html's attributes.
FRAME = """() => {
	const R = (e) => e.getBoundingClientRect();
	const side = document.querySelector('.side');
	const cards = [...document.querySelectorAll('.dashboard > .dash-grid > .dash-row > .card')].map(R).filter((r) => r.width > 0);
	const grid = document.querySelector('.dashboard > .dash-grid');
	const page = R(document.querySelector('.page'));
	const head = document.querySelector('.page-top');
	return {
		side: side && getComputedStyle(side).display !== 'none' ? R(side).right : 0,
		left: Math.min(...cards.map((c) => c.left)), right: Math.max(...cards.map((c) => c.right)),
		vw: document.documentElement.clientWidth,
		cols: grid ? Number(getComputedStyle(grid).getPropertyValue('--cols')) : 0,
		pad: cards.length ? parseFloat(getComputedStyle(document.querySelector('.dashboard > .dash-grid > .dash-row > .card')).paddingLeft) : 0,
		gap: grid ? parseFloat(getComputedStyle(grid).rowGap) : 0,
		page: [page.left, page.right], head: head ? R(head).top : null,
		html: { ...document.documentElement.dataset },
	};
}"""


def near(a, b, what):
	check(abs(a - b) <= 1, f'{what}: {a} px, not {b}')


def held_hello(page, then):
	"""Reloads the page with its hello held: `then()` while the computer hasn't been asked anything."""
	held = []
	page.route(re.compile(r'/api/v1/hello'), lambda r: held.append(r))
	page.reload()
	until(page, lambda: held, 'the page asking for hello')
	then()
	for r in held:
		r.continue_()
	page.unroute(re.compile(r'/api/v1/hello'))


def test_layout(T):
	"""The layout menu: the page's width, the dashboards' columns, the density and the space at the
	window's edges, each doing what it says; kept across a reload and in place before the computer is
	asked anything (no jump); Reset; a kept value that is no pick counts as none; on a phone's width
	two columns whatever is picked."""
	page = T.page(viewport={'width': 1920, 'height': 1080})
	page.goto(BASE + '/#/tab/overview')
	expect(page.get_by_role('meter', name='CPU')).to_have_attribute('aria-valuetext', re.compile(r'\d'))
	f = page.evaluate(FRAME)
	check(f['html'].get('width') == 'full' and f['html'].get('columns') == 'auto' and f['html'].get('density') == 'normal' and f['html'].get('inset') == 'normal', f'until picked: {f["html"]}')
	# The whole window: its edges 12 px from the side bar and from the window; 8 columns on 1920.
	near(f['left'] - f['side'], 12, 'the page\'s space beside the side bar')
	near(f['vw'] - f['right'], 12, 'the page\'s space at the window\'s edge')
	check(f['cols'] == 8, f'{f["cols"]} columns on 1920 px, not 8')
	near(f['pad'], 12, 'a card\'s padding')
	shot(page, '06-layout-default', full=False)

	button = page.get_by_role('button', name='Layout')
	button.click()
	menu = page.get_by_role('menu')
	expect(menu.get_by_role('menuitemradio')).to_have_count(12)

	def pick(group, item, done, what):
		menu.get_by_role('group', name=group).get_by_role('menuitemradio', name=item, exact=True).click()
		expect(menu.get_by_role('group', name=group).get_by_role('menuitemradio', name=item, exact=True)).to_have_attribute('aria-checked', 'true')
		until(page, lambda: done(page.evaluate(FRAME)), what)

	pick('Columns', '4', lambda f: f['cols'] == 4, 'four columns')
	pick('Columns', '8 where they fit', lambda f: f['cols'] == 8, 'eight columns')
	pick('Density', 'Compact', lambda f: f['pad'] == 8 and f['gap'] == 8, 'compact cards')
	pick('Density', 'Roomy', lambda f: f['pad'] == 16 and f['gap'] == 16, 'roomy cards')
	pick('Space at the edges', 'None', lambda f: abs(f['left'] - f['side']) <= 1 and abs(f['vw'] - f['right']) <= 1, 'no space at the edges')
	pick('Space at the edges', 'Large', lambda f: abs(f['left'] - f['side'] - 24) <= 1 and abs(f['vw'] - f['right'] - 24) <= 1, '24 px at the edges')
	pick('Width', 'At most 1280 px', lambda f: abs(f['page'][1] - f['page'][0] - 1280) <= 1, 'a page 1280 px wide')
	f = page.evaluate(FRAME)
	near(f['page'][0] - f['side'], f['vw'] - f['page'][1], 'the narrow page between the side bar and the window\'s edge')
	page.keyboard.press('Escape')
	expect(menu).to_be_hidden()
	shot(page, '06-layout-picked', full=False)

	# A reload: every pick in place before the computer is asked anything, and after.
	picked = {'width': 'fixed', 'columns': '8', 'density': 'roomy', 'inset': 'large'}
	held_hello(page, lambda: check({k: page.evaluate(f'document.documentElement.dataset.{k}') for k in picked} == picked, 'the picks before the computer answers'))
	expect(page.get_by_role('meter', name='CPU')).to_have_attribute('aria-valuetext', re.compile(r'\d'))
	f = page.evaluate(FRAME)
	check(f['pad'] == 16 and abs(f['page'][1] - f['page'][0] - 1280) <= 1, f'after a reload: {f}')

	# Reset: what is there until picked.
	button.click()
	menu.get_by_role('menuitem', name='Reset').click()
	until(page, lambda: page.evaluate(FRAME)['html'].get('width') == 'full' and page.evaluate(FRAME)['pad'] == 12, 'the layout reset')
	check(page.evaluate("localStorage.getItem('elamon.layout')") is None, 'Reset kept a layout')
	page.keyboard.press('Escape')

	# What is no pick counts as none; a pick that is, as picked.
	page.evaluate("""localStorage.setItem('elamon.layout', JSON.stringify({ density: 'huge', columns: '12', inset: 'small' }))""")
	# What is folded kept as no table of them: as none folded, not every group unshown (G174).
	page.evaluate("localStorage.setItem('elamon.folded', 'null')")
	page.reload()
	expect(page.locator('ul.t-rows').first).to_be_visible()
	expect(page.get_by_role('meter', name='CPU')).to_have_attribute('aria-valuetext', re.compile(r'\d'))
	f = page.evaluate(FRAME)
	check(f['html'].get('density') == 'normal' and f['html'].get('columns') == 'auto' and f['html'].get('inset') == 'small', f'kept nonsense: {f["html"]}')
	near(f['vw'] - f['right'], 8, 'small space at the edges')

	# A phone: two columns, eight picked or not.
	phone = T.page(viewport=PHONE, is_mobile=True, has_touch=True, device_scale_factor=2)
	phone.add_init_script("localStorage.setItem('elamon.layout', JSON.stringify({ columns: '8' }))")
	phone.goto(BASE + '/#/tab/overview')
	expect(phone.get_by_role('meter', name='CPU')).to_have_attribute('aria-valuetext', re.compile(r'\d'))
	check(phone.evaluate(FRAME)['cols'] == 2, 'a phone with eight columns picked')


SIDE = re.compile(r'dashboards and tools$')


def test_shell(T):
	"""The frame on a wide window: one side bar with the dashboards, the admin panel's sections and
	the editor; the admin panel and the editor in it, Escape back to the dashboards (a menu's Escape
	closes the menu); keys 1–9; the side bar folded to its icons and back, kept before the computer is
	asked anything; the bar over the page in place while it scrolls, the editor's tools under it; Tab
	from the side bar to the bar to the page. On a phone's width: no side bar, the tabs at the top."""
	page = T.page()
	page.goto(BASE + '/#/tab/overview')
	side = page.get_by_role('navigation', name=SIDE)
	tablist = side.get_by_role('tablist', name='Dashboards')
	expect(tablist).to_be_visible()
	expect(tablist.get_by_role('tab', name='Overview')).to_have_attribute('aria-selected', 'true')
	u = ui(page)
	titles = {d['id']: d.get('title') or d['id'] for d in u['dashboards']}
	tabs = [t for t in dict.fromkeys(u['tabs']) if t in titles]
	check(len(tabs) >= 2, f'the test profile has {len(tabs)} tabs')
	# One navigation: no "Back" to the dashboards anywhere, Edit and Admin only in the side bar.
	expect(page.locator('.page-top').get_by_role('link', name='Admin')).to_have_count(0)
	expect(page.locator('.page-top').get_by_role('link', name='Edit this dashboard')).to_have_count(0)

	# 2: the second tab, the same stream (the address follows).
	page.locator('main').focus()
	page.keyboard.press('2')
	expect(tablist.get_by_role('tab', name=titles[tabs[1]], exact=True)).to_have_attribute('aria-selected', 'true')
	expect(page).to_have_url(re.compile(f'#/tab/{re.escape(tabs[1])}$'))

	# The admin panel from the side bar, its section marked there; no header of its own.
	side.get_by_role('navigation', name='Admin sections').get_by_role('link', name='Clients').click()
	expect(page).to_have_url(re.compile(r'#/admin/clients$'))
	expect(side.get_by_role('link', name='Clients')).to_have_attribute('aria-current', 'page')
	expect(page.get_by_role('link', name=re.compile('Back'))).to_have_count(0)
	expect(page.get_by_role('heading', name='Clients')).to_be_visible()
	# The arrows move along the dashboards here without leaving the admin panel.
	tablist.get_by_role('tab', name=titles[tabs[0]], exact=True).focus()
	page.keyboard.press('ArrowDown')
	expect(tablist.get_by_role('tab', name=titles[tabs[1]], exact=True)).to_be_focused()
	expect(page).to_have_url(re.compile(r'#/admin/clients$'))
	# A menu the focus leaves (Tab out of it) closes: Escape is the page's again.
	page.get_by_role('button', name='Layout').click()
	expect(page.get_by_role('menuitem', name='Reset')).to_be_visible()
	page.get_by_role('menuitem', name='Reset').focus()
	page.keyboard.press('Tab')
	expect(page.get_by_role('menuitem', name='Reset')).to_be_hidden()
	# A menu open: Escape closes it and stays.
	page.get_by_role('button', name='More').click()
	expect(page.get_by_role('menuitem', name='Forget this browser')).to_be_visible()
	page.keyboard.press('Escape')
	expect(page.get_by_role('menuitem', name='Forget this browser')).to_be_hidden()
	expect(page).to_have_url(re.compile(r'#/admin/clients$'))
	# Escape: back to the dashboard last open.
	page.keyboard.press('Escape')
	expect(page).to_have_url(re.compile(f'#/tab/{re.escape(tabs[1])}$'))
	expect(tablist.get_by_role('tab', name=titles[tabs[1]], exact=True)).to_have_attribute('aria-selected', 'true')
	# 1 from the admin panel: the first tab.
	page.goto(BASE + '/#/admin/overview')
	expect(page.get_by_role('heading', name='Overview')).to_be_visible()
	page.keyboard.press('1')
	expect(page).to_have_url(re.compile(f'#/tab/{re.escape(tabs[0])}$'))
	expect(tablist.get_by_role('tab', name=titles[tabs[0]], exact=True)).to_have_attribute('aria-selected', 'true')

	# A page opened over a tab: the tab marked, Edit for the page.
	page.get_by_role('meter', name='CPU').click()
	expect(page).to_have_url(re.compile(r'#/tab/cpu$'))
	expect(tablist.get_by_role('tab', name=titles[tabs[0]], exact=True)).to_have_attribute('aria-selected', 'true')
	expect(side.get_by_role('link', name='Edit this dashboard')).to_have_attribute('href', '#/edit/cpu')
	page.go_back()
	expect(page).to_have_url(re.compile(f'#/tab/{re.escape(tabs[0])}$'))

	# The editor from the side bar, for the dashboard on screen; its tools stick under the bar. Its
	# first preview held back a while, as on a slow computer (E31): the canvas is drawn in full only
	# once the preview is there, and the page is scrolled only then.
	held = []

	def held_preview(route):
		if not held:
			held.append(route)
			time.sleep(2)
		route.continue_()

	page.route(re.compile(r'/api/v1/admin/preview$'), held_preview)
	side.get_by_role('link', name='Edit this dashboard').click()
	expect(page).to_have_url(re.compile(f'#/edit/{re.escape(tabs[0])}$'))
	expect(page.get_by_role('heading', name=re.compile('^Edit: '))).to_be_visible()
	expect(side.get_by_role('link', name='Edit this dashboard')).to_have_attribute('aria-current', 'page')
	expect(page.locator('.ed-preview-note')).to_have_text(re.compile(r'^As the service would show it'))
	check(held, 'the editor asked for no preview')
	page.unroute(re.compile(r'/api/v1/admin/preview$'))
	# The wheel over the page, not over the side bar (which scrolls itself where it is taller than the window).
	under = "Math.abs(document.querySelector('.ed-tools').getBoundingClientRect().top - document.querySelector('.page-top').getBoundingClientRect().bottom) <= 1"
	wheel_until(page, (900, 400), lambda: page.evaluate('scrollY') > 0 and page.evaluate(under), 'the editor\'s tools under the bar')
	check(page.evaluate("document.querySelector('.page-top').getBoundingClientRect().top") == 0, 'the bar left the top while the editor scrolled')
	page.keyboard.press('Escape')
	expect(page).to_have_url(re.compile(f'#/tab/{re.escape(tabs[0])}$'))

	# The bar over the page stays while it scrolls.
	page.set_viewport_size({'width': 1366, 'height': 480})
	expect(page.get_by_role('meter', name='CPU')).to_have_attribute('aria-valuetext', re.compile(r'\d'))
	wheel_until(page, (900, 300), lambda: page.evaluate('scrollY') > 0, 'the dashboard scrolled')
	check(page.evaluate("document.querySelector('.page-top').getBoundingClientRect().top") == 0, 'the bar left the top while the page scrolled')
	page.set_viewport_size(WIDE)

	# Tab: the side bar first, then the bar, then the page.
	order = page.evaluate("""() => {
		const all = [...document.querySelectorAll('button, a[href], [tabindex="0"], input, select')].filter((e) => e.getBoundingClientRect().width > 0 && !e.closest('[hidden]'));
		const at = (sel) => all.findIndex((e) => e.closest(sel));
		return [at('.side'), at('.page-top'), at('.page-body')];
	}""")
	check(order[0] < order[1] < order[2], f'Tab goes side bar, bar, page at {order}')

	# Folded to its icons: names for the screen reader and in the tooltips, kept across a reload.
	wide = page.evaluate("document.querySelector('.side').getBoundingClientRect().width")
	side.get_by_role('button', name='Fold the side bar to its icons').click()
	until(page, lambda: page.evaluate('document.documentElement.dataset.side') == 'rail', 'the side bar folded')
	until(page, lambda: page.evaluate("document.querySelector('.side').getBoundingClientRect().width") < wide / 2, 'a narrow side bar')
	expect(tablist.get_by_role('tab', name=titles[tabs[0]], exact=True)).to_be_visible()
	check(page.evaluate("document.querySelector('.side .tab').title") != '', 'a folded tab has no tooltip')
	held_hello(page, lambda: check(page.evaluate('document.documentElement.dataset.side') == 'rail', 'unfolded before the computer answers'))
	expect(tablist).to_be_visible()
	side.get_by_role('button', name='Open the side bar out').click()
	until(page, lambda: page.evaluate('document.documentElement.dataset.side') == 'open', 'the side bar open again')
	shot(page, '07-shell-wide', full=False)

	# A phone's width: no side bar; the tabs at the top; the admin panel's sections a row of their own.
	phone = T.page(viewport=PHONE, is_mobile=True, has_touch=True, device_scale_factor=2)
	phone.goto(BASE + '/#/tab/overview')
	expect(phone.get_by_role('tablist', name='Dashboards')).to_be_visible()
	expect(phone.get_by_role('navigation', name=SIDE)).to_be_hidden()
	# With settings somewhere deep, as `elamond setup --check` names it.
	deep = '/srv/' + 'a_long_name_of_a_folder' * 5
	def in_deep(route):
		state = route.fetch().json()
		state['setup'] = [*(state.get('setup') or []), {'ok': True, 'text': f'settings read ({deep})'}]
		route.fulfill(json=state)
	phone.route('**/api/v1/admin/state', in_deep)
	phone.locator('.page-top').get_by_role('link', name='Admin').click()
	expect(phone).to_have_url(re.compile(r'#/admin$'))
	expect(phone.get_by_text(deep)).to_be_visible()
	expect(phone.get_by_role('navigation', name='Admin sections')).to_be_visible()
	expect(phone.get_by_role('tablist', name='Dashboards')).to_be_visible()
	width = phone.evaluate('[document.documentElement.scrollWidth, document.documentElement.clientWidth]')
	check(width[0] <= width[1] + 1, f'the page is wider than a phone: {width[0]} px in {width[1]}')
	shot(phone, '07-shell-phone-admin')


def pixel(page, locator, inset):
	"""The colour the page draws `inset` px in from the left edge of an element, halfway down it."""
	box = locator.bounding_box()
	png = page.screenshot(clip={'x': box['x'] + inset, 'y': box['y'] + box['height'] / 2, 'width': 1, 'height': 1}, animations='disabled')
	return page.evaluate("""async (bytes) => {
		const image = await createImageBitmap(new Blob([new Uint8Array(bytes)], { type: 'image/png' }));
		const ctx = new OffscreenCanvas(1, 1).getContext('2d');
		ctx.drawImage(image, 0, 0);
		return [...ctx.getImageData(0, 0, 1, 1).data];
	}""", list(png))


def activity(page, what):
	return [e for e in api(page, '/api/v1/admin/activity?limit=200')['entries'] if e.get('what') == what]


def test_action(T):
	"""An action with `confirm`: its question; cancelled, nothing runs; confirmed, its output. How a
	command ended said as it ends and under its button; its output shown by itself where it failed
	or timed out, once; an answer that didn't come said as such (G211)."""
	page = T.page()
	posts = []
	page.on('request', lambda r: r.method == 'POST' and '/api/v1/actions/' in r.url and posts.append(r.url))
	page.goto(BASE + '/#/tab/control')
	button = page.get_by_role('button', name='Greet', exact=True)
	expect(button).to_be_enabled()
	before = len(activity(page, 'action Greet'))

	button.click()
	question = page.get_by_role('dialog', name='Greet?')
	expect(question).to_be_visible()
	shot(page, '06-action-question', full=False)
	question.get_by_role('button', name='Cancel').click()
	expect(question).to_be_hidden()
	# The run is over once the button is back: it asked nothing of the computer.
	expect(button).to_be_enabled()
	check(not posts, f'cancelled, yet the page asked: {posts}')
	check(len(activity(page, 'action Greet')) == before, 'cancelled, yet the activity log has a run')

	button.click()
	expect(question).to_be_visible()
	question.get_by_role('button', name='Greet', exact=True).click()
	outcome = page.get_by_role('button', name='Greet: Done')
	expect(outcome).to_be_visible()
	outcome.click()
	output = page.get_by_role('dialog', name='Greet', exact=True)
	expect(output).to_contain_text('hello from the browser test')
	shot(page, '07-action-output', full=False)
	output.get_by_role('button', name='Close').click()
	expect(output).to_be_hidden()
	check(len(posts) == 1, f'{len(posts)} requests to run it, not one')
	runs = activity(page, 'action Greet')
	check(len(runs) == before + 1 and runs[0]['result'] == 'ok', f'the activity log has not one run more, ok: {runs}')

	# A run that takes a while goes on across another tab and back: the button drawn again still
	# waits for it, can't start it again, and says how it ended (G170).
	nap = page.get_by_role('button', name='Nap', exact=True)
	nap.click()
	expect(nap).to_have_attribute('aria-busy', 'true')
	# It keeps the focus while it runs (G175).
	expect(nap).to_be_focused()
	page.get_by_role('tab', name='Overview').click()
	expect(page.get_by_role('meter', name='CPU')).to_be_visible()
	page.get_by_role('tab', name='Control').click()
	nap = page.get_by_role('button', name='Nap', exact=True)
	expect(nap).to_have_attribute('aria-busy', 'true')
	expect(nap).to_be_disabled()
	expect(page.get_by_role('button', name='Nap: Done')).to_be_visible()
	check(len(posts) == 2 and len(activity(page, 'action Nap')) == 1, f'Nap ran {len(activity(page, "action Nap"))} times ({len(posts) - 1} asked)')

	# A command that ends well: said at the foot of the page and under its button; its output only
	# on asking (Greet's, above).
	toasts = page.locator('#toasts')
	quiet = page.get_by_role('button', name='Quiet', exact=True)
	quiet.click()
	expect(page.get_by_role('button', name='Quiet: Done')).to_be_visible()
	expect(toasts.get_by_text('Quiet: Done', exact=True)).to_be_visible()
	expect(page.get_by_role('dialog')).to_have_count(0)

	# One that fails: its output shown by itself as it ends; drawn again (another tab and back), it
	# says how it ended under its button and doesn't show it again.
	page.get_by_role('button', name='Fail', exact=True).click()
	failed = page.get_by_role('dialog', name='Fail', exact=True)
	expect(failed).to_contain_text('it went wrong')
	expect(failed).to_contain_text('Exit 3')
	note = toasts.get_by_text('Fail: Exit 3', exact=True)
	expect(note).to_be_visible()
	# Over the dialog's backdrop, in its own colour, not dimmed by it (G213).
	colour = pixel(page, note, 4)
	own = note.evaluate('(e) => getComputedStyle(e).backgroundColor')
	check(own == f'rgb({colour[0]}, {colour[1]}, {colour[2]})', f'the note is drawn {colour}, its own colour is {own}')
	shot(page, '07-action-failed', full=False)
	failed.get_by_role('button', name='Close').click()
	expect(failed).to_be_hidden()
	expect(page.get_by_role('button', name='Fail: Exit 3')).to_be_visible()
	page.get_by_role('tab', name='Overview').click()
	expect(page.get_by_role('meter', name='CPU')).to_be_visible()
	page.get_by_role('tab', name='Control').click()
	expect(page.get_by_role('button', name='Fail: Exit 3')).to_be_visible()
	page.wait_for_timeout(500)
	expect(page.get_by_role('dialog')).to_have_count(0)

	# One stopped at its timeout: the same.
	page.get_by_role('button', name='Slow', exact=True).click()
	slow = page.get_by_role('dialog', name='Slow', exact=True)
	expect(slow).to_contain_text('Timed out')
	expect(toasts.get_by_text('Slow: Timed out', exact=True)).to_be_visible()
	slow.get_by_role('button', name='Close').click()
	expect(slow).to_be_hidden()

	# One ended by a signal, with no exit code: the same, not "Done" (A173).
	page.get_by_role('button', name='Struck', exact=True).click()
	struck = page.get_by_role('dialog', name='Struck', exact=True)
	expect(struck).to_contain_text('as far as it got')
	expect(struck).to_contain_text('Ended by a signal')
	expect(toasts.get_by_text('Struck: Ended by a signal', exact=True)).to_be_visible()
	struck.get_by_role('button', name='Close').click()
	expect(page.get_by_role('button', name='Struck: Ended by a signal')).to_be_visible()

	# A name with ": " in it, whole on the button that confirms it and as it ends (G214).
	page.get_by_role('button', name='Backup: home', exact=True).click()
	backup = page.get_by_role('dialog', name='Backup: home?')
	backup.get_by_role('button', name='Backup: home', exact=True).click()
	expect(toasts.get_by_text('Backup: home: Done', exact=True)).to_be_visible()

	# Back with a question open, and with an output: neither stays over the page before, and nothing
	# is run; the button there again.
	ran = len(posts)
	page.get_by_role('tab', name='Overview').click()
	expect(page.get_by_role('meter', name='CPU')).to_be_visible()
	page.get_by_role('tab', name='Control').click()
	page.get_by_role('button', name='Greet', exact=True).click()
	expect(question).to_be_visible()
	page.go_back()
	expect(page.get_by_role('meter', name='CPU')).to_be_visible()
	expect(page.locator('dialog')).to_have_count(0)
	page.go_forward()
	page.get_by_role('button', name='Struck: Ended by a signal').click()
	expect(struck).to_be_visible()
	page.go_back()
	expect(page.get_by_role('meter', name='CPU')).to_be_visible()
	expect(page.locator('dialog')).to_have_count(0)
	page.go_forward()
	expect(page.get_by_role('button', name='Greet', exact=True)).to_be_enabled()
	expect(page.get_by_role('button', name='Greet', exact=True)).to_have_attribute('aria-busy', 'false')
	check(len(posts) == ran, 'Back over a question ran something')

	# The connection gone before the answer: the action may have run, rather than "can't reach".
	page.route('**/api/v1/actions/quiet', lambda route: route.abort('connectionreset'))
	quiet.click()
	expect(toasts.get_by_text('The answer didn’t arrive: the action may have run', exact=True)).to_be_visible()
	expect(toasts.get_by_text('Can’t reach the computer')).to_have_count(0)
	page.unroute('**/api/v1/actions/quiet')
	# The browser offline: the computer out of reach, as before, not "may have run".
	page.context.set_offline(True)
	quiet.click()
	expect(toasts.get_by_text('Can’t reach the computer')).to_be_visible()
	page.context.set_offline(False)
	# The browser's own lines about the requests it reset or couldn't make are what this part wants.
	page.watch.errors = [e for e in page.watch.errors if 'ERR_CONNECTION_RESET' not in e[1] and 'ERR_INTERNET_DISCONNECTED' not in e[1]]


def test_rows(T):
	"""A row of Processes opened: its buttons stay the same elements while the readings come in, so
	the focus stays on one and a click, or Enter, lands (G169); nothing is run (the action's question
	is cancelled)."""
	page = T.page()
	page.goto(BASE + '/#/tab/processes')
	# The service's own row: a process that stays while the test looks (the busiest may end, and its
	# row with it).
	first = page.locator('li.t-row', has_text='elamond').first
	expect(first).to_be_visible()
	first.locator('button.t-main, button.t-details').first.click()
	# The row moves as the list is sorted by the readings: its sheet is the one open.
	quit_ = page.locator('.t-sheet').first.get_by_role('button', name='Quit', exact=True)
	expect(quit_).to_be_visible()
	button = quit_.element_handle()
	button.focus()
	page.wait_for_timeout(2500)
	check(page.evaluate('(b) => b.isConnected && document.activeElement === b', button), 'the opened row\'s button was made anew, or lost the focus as the rows were sorted')
	# Enter on it, the readings having come since: the button asks first.
	page.keyboard.press('Enter')
	sure = page.get_by_role('dialog')
	expect(sure).to_be_visible()
	sure.get_by_role('button', name='Cancel').click()
	expect(sure).to_be_hidden()


TALL = 'elamond.d/tall-test.toml'


def tall(profile, title):
	"""A drop-in with a dashboard far taller than the window, a row each widget, a tab of the owner's profile."""
	rows = ''.join(f'\n[[dashboards.tall.widgets]]\nid = "row{i}"\ntype = "value"\nvalue = "cpu.usage"\nlabel = "Row {i}"\nspan = 4\n' for i in range(16))
	return f'[dashboards.tall]\ntitle = "{title}"\nicon = "rocket"\n{rows}\n[profiles.{profile}]\ndashboards = ["overview", "processes", "sensors", "control", "tall"]\n'


def test_scroll(T):
	"""A new `ui` (the settings taken up again) leaves the dashboard where it was scrolled to, and the
	side bar where it was (G199); another tab opens from its top; a dashboard that went shows the first tab from its top. A window as
	wide as a dashboard detached has 8 columns and one beside the side bar 4: the page drawn anew is
	laid out at its width at once, not taller only once it is seen."""
	page = T.page(viewport={'width': 1600, 'height': 480}, allow=[(404, r'^/api/v1/admin/file$')])
	page.goto(BASE + '/#/admin')
	expect(page.get_by_role('heading', name='Overview')).to_be_visible()
	try:
		save_file(page, TALL, tall(T.profile, 'Tall'))
		page.goto(BASE + '/#/tab/tall')
		expect(page.get_by_role('region', name='Row 15', exact=True)).to_contain_text(re.compile(r'\d\s*%'))
		side = page.locator('.side-scroll')
		check(side.evaluate('(e) => e.scrollHeight > e.clientHeight + 40'), 'the side bar doesn\'t scroll in a window 480 px high')
		side.evaluate('(e) => { e.scrollTop = 40; }')
		page.evaluate('window.scrollTo(0, document.documentElement.scrollHeight)')
		y = page.evaluate('scrollY')
		check(y > 1000, f'the dashboard scrolled only {y} px')

		save_file(page, TALL, tall(T.profile, 'Tall again'))
		expect(page.get_by_role('tab', name='Tall again')).to_be_visible()
		check(page.evaluate('scrollY') == y, f'a new ui scrolled the page from {y} to {page.evaluate("scrollY")} px')
		# Laid out at its width once seen, and the stream's next lines drawn in it.
		page.wait_for_timeout(1500)
		check(page.evaluate('scrollY') == y, f'the page scrolled from {y} to {page.evaluate("scrollY")} px after a new ui')
		check(side.evaluate('(e) => e.scrollTop') == 40, f'a new ui scrolled the side bar to {side.evaluate("(e) => e.scrollTop")} px')

		# Its own tab pressed: it stays there. Another's: from its top, and back again too.
		page.get_by_role('tab', name='Tall again').click()
		page.wait_for_timeout(300)
		check(page.evaluate('scrollY') == y, f'the tab on screen pressed scrolled the page from {y} to {page.evaluate("scrollY")} px')
		page.get_by_role('tab', name='Overview').click()
		expect(page.get_by_role('meter', name='CPU')).to_be_visible()
		check(page.evaluate('scrollY') == 0, f'another tab opened scrolled {page.evaluate("scrollY")} px down')
		page.get_by_role('tab', name='Tall again').click()
		expect(page.get_by_role('region', name='Row 15', exact=True)).to_contain_text(re.compile(r'\d\s*%'))
		check(page.evaluate('scrollY') == 0, f'a tab come back to is scrolled {page.evaluate("scrollY")} px down')
		page.evaluate('window.scrollTo(0, document.documentElement.scrollHeight)')

		# Gone: the first tab, from its top.
		delete_file(page, TALL)
		expect(page.get_by_role('tab', name='Tall again')).to_have_count(0)
		expect(page.get_by_role('tab', name='Overview')).to_have_attribute('aria-selected', 'true')
		check(page.evaluate('scrollY') == 0, f'the first tab, shown for a dashboard that went, is scrolled {page.evaluate("scrollY")} px')
	finally:
		delete_file(page, TALL)


UPSD = os.environ.get('BROWSER_UPSD', '')
CHARTS = 'elamond.d/charts-test.toml'
# What a file source of the charts' dashboard reads: a wave, with a gap of a few seconds in it.
WAVE = WORK / 'wave'
# The long ranges as fixtures/0.11.6/ui-ranges.toml has them, and as a person might write them.
RANGES = ['1h', '12h', '24h', '36h', '48h', '7d', '30d', '1y', 'all']
SHUFFLED = ['all', '48h', '1h', '36h', '12h', '7d', '1y', '30d', '24h']
CHIPS = ['10 min', '1 h', '12 h', '24 h', '36 h', '48 h', '7 days', '30 days', 'Year', 'All']


def charts(profile, ranges, title='Charts'):
	"""A drop-in with the long ranges `ranges`, and a dashboard of a graph of each kind (a fixed
	scale, two series, a file's value with a gap, 2 minutes of it), a timeline of the simulated
	upsd's UPS and a graph without ranges to pick, a tab of the owner's profile."""
	host, port = UPSD.rsplit(':', 1)
	names = ', '.join(f'"{r}"' for r in ranges)
	return f"""[history]
ranges = [{names}]

[sources.rack]
kind = "nut"
ups = "rack"
host = "{host}"
port = {port}

[sources.wave]
kind = "file"
path = "{WAVE}"
format = "text"
interval = 1

[dashboards.charts]
title = "{title}"
icon = "rocket"

[[dashboards.charts.widgets]]
id = "load"
type = "graph"
values = ["cpu.usage"]
labels = ["CPU"]
label = "Load"
min = 0
max = 100
span = 4

[[dashboards.charts.widgets]]
id = "memory"
type = "graph"
values = ["mem.used", "swap.used"]
labels = ["RAM", "Swap"]
colors = ["memory", "swap"]
label = "Memory"
height = "large"
span = 4

[[dashboards.charts.widgets]]
id = "wave"
type = "graph"
values = ["wave.text"]
labels = ["Wave"]
label = "Wave"
range = 120
span = 4

[[dashboards.charts.widgets]]
id = "power"
type = "timeline"
source = "rack"
label = "Rack power"
range = 600
legend = "both"
span = 4

[[dashboards.charts.widgets]]
id = "plain"
type = "graph"
values = ["cpu.usage"]
labels = ["CPU"]
label = "Plain"
ranges = false
span = 4

[profiles.{profile}]
dashboards = ["overview", "processes", "sensors", "control", "charts"]
"""


def delete_file(page, name):
	f = fetch(page, f'/api/v1/admin/file?name={name}')
	if f['status'] == 200:
		api(page, '/api/v1/admin/file/delete', 'POST', {'name': name, 'base': f['json']['hash']})


class Wave:
	"""The wave file written each half second; from `gap_after` seconds on, for `gap` seconds, not there."""

	def __init__(self, gap_after=4, gap=6):
		self.stop = threading.Event()
		self.started = time.monotonic()
		self.gap = (gap_after, gap_after + gap)
		self.thread = threading.Thread(target=self.run, daemon=True)
		self.thread.start()

	def run(self):
		i = 0
		while not self.stop.is_set():
			since = time.monotonic() - self.started
			if self.gap[0] <= since < self.gap[1]:
				WAVE.unlink(missing_ok=True)
			else:
				part = WAVE.with_suffix('.part')
				part.write_text(f'{50 + 30 * math.sin(i / 6) + 10 * math.sin(i / 2.3):.1f}\n')
				part.replace(WAVE)
			i += 1
			self.stop.wait(0.5)

	def end(self):
		self.stop.set()
		self.thread.join(timeout=5)


class Settled:
	"""When the page last asked for its `ui`: the settings taken up, and a source's values first had
	(the simulated UPS coming up, again after each change of the settings), each change it, and the
	dashboard is drawn anew, which ends a drag under way. `wait()`: the UPS on the timeline, and the
	`ui` held still a while."""

	QUIET_S = 2

	def __init__(self, page):
		self.page = page
		self.asked = time.monotonic()
		page.on('request', self.request)

	def request(self, r):
		if urlsplit(r.url).path == '/api/v1/ui':
			self.asked = time.monotonic()

	def wait(self):
		bar = self.page.get_by_role('region', name='Rack power', exact=True).get_by_role('img')
		expect(bar).to_have_attribute('aria-label', re.compile(r': On (line|battery)'))
		until(self.page, lambda: time.monotonic() - self.asked > self.QUIET_S, 'the page\'s ui to hold still')


def history_of(widget, range_):
	"""Whether a response is the page's GET /api/v1/history of `widget` for `range_`."""
	def match(r):
		u = urlsplit(r.url)
		return u.path == '/api/v1/history' and f'widget={widget.replace("/", "%2F")}' in u.query and f'range={range_}' in u.query
	return match


def test_ranges(T):
	"""Long ranges of the settings' own ([history] ranges, written in no order): the chips over a
	graph and a timeline by length, each said by its name; 36 h asked for by its name and drawn; the
	pick kept while the settings are taken up again, and the live range again, without a word, once
	they no longer offer it."""
	page = T.page(viewport={'width': 1920, 'height': 1080}, allow=[(404, r'^/api/v1/admin/file$')])
	page.goto(BASE + '/#/admin')
	expect(page.get_by_role('heading', name='Overview')).to_be_visible()
	wave = Wave()
	try:
		save_file(page, CHARTS, charts(T.profile, SHUFFLED))
		settled = Settled(page)
		page.goto(BASE + '/#/tab/charts')
		settled.wait()
		load = page.get_by_role('region', name='Load', exact=True)
		chart = load.get_by_role('img')
		expect(chart).to_have_attribute('aria-label', re.compile(r'^Last 10 min: CPU \d'))
		expect(load.get_by_role('radiogroup', name='Time shown').get_by_role('radio')).to_have_text(CHIPS)
		expect(page.get_by_role('region', name='Rack power', exact=True).get_by_role('radio')).to_have_text(CHIPS)
		shot(page, '22-ranges-chips', full=False)

		thirty_six = load.get_by_role('radio', name='36 h', exact=True)
		with page.expect_response(history_of('charts/load', '36h')) as got:
			thirty_six.click()
		check(got.value.status == 200, f'36 h answered {got.value.status}: {got.value.text()[:300]}')
		body = got.value.json()
		# 36 hours from the 5-minute points, 432 of them at most (docs/config.md, "The long history").
		check(body.get('step_ms') == 300_000 and len(body.get('t', [])) <= 432, f'36 h came as {body.get("step_ms")} ms × {len(body.get("t", []))}')
		expect(chart).to_have_attribute('aria-label', re.compile(r'^Last 36 h: CPU \d'))
		expect(thirty_six).to_have_attribute('aria-checked', 'true')
		shot(page, '23-ranges-36h', full=False)

		# The settings taken up again: the dashboard drawn anew asks for 36 h again, and shows it.
		with page.expect_response(history_of('charts/load', '36h')) as again:
			save_file(page, CHARTS, charts(T.profile, SHUFFLED, title='Charts again'))
		check(again.value.status == 200, f'36 h asked again answered {again.value.status}')
		expect(page.get_by_role('tab', name='Charts again')).to_be_visible()
		expect(load.get_by_role('radio', name='36 h', exact=True)).to_have_attribute('aria-checked', 'true')
		expect(chart).to_have_attribute('aria-label', re.compile(r'^Last 36 h: CPU \d'))

		# No longer offered: the live range again, with no note and nothing asked.
		asked = []
		page.on('request', lambda r: 'range=36h' in r.url and asked.append(r.url))
		save_file(page, CHARTS, charts(T.profile, [r for r in SHUFFLED if r != '36h']))
		expect(load.get_by_role('radio', name='36 h', exact=True)).to_have_count(0)
		expect(load.get_by_role('radio', name='10 min', exact=True)).to_have_attribute('aria-checked', 'true')
		expect(chart).to_have_attribute('aria-label', re.compile(r'^Last 10 min: CPU \d'))
		expect(load.get_by_text(re.compile('Couldn’t load'))).to_have_count(0)
		check(not asked, f'a range no longer offered was asked for: {asked}')
	finally:
		wave.end()
		delete_file(page, CHARTS)


def span_of(label):
	"""The span a zoomed chart's description says, in seconds ("3 min of 10 min: …" → 180); None for one shown whole."""
	m = re.match(r'^(\d+) (s|min|h|days?) of ', label or '')
	return int(m.group(1)) * {'s': 1, 'min': 60, 'h': 3600, 'day': 86400, 'days': 86400}[m.group(2)] if m else None


def age_of(tip):
	"""How long ago the moment a live graph's pointer reads was, in seconds; None while it reads none."""
	if not tip.is_visible():
		return None
	text = tip.text_content() or ''
	if text.startswith('now'):
		return 0
	m = re.match(r'^(\d+) (s|min) ago', text)
	return int(m.group(1)) * (60 if m.group(2) == 'min' else 1) if m else None


def at(locator, share, y=0.5):
	"""A point on `locator`: `share` of its width from its left, `y` of its height from its top."""
	b = locator.bounding_box()
	return b['x'] + b['width'] * share, b['y'] + b['height'] * y


# The wheel's events as the page's own listener at the window sees them: whether one was taken.
WHEELS = "() => { window.__wheels = []; addEventListener('wheel', (e) => __wheels.push(e.defaultPrevented), { passive: true }); }"
THEMES = ['light', 'dark', 'black']


def test_zoom(T):
	"""A graph zoomed by a drag, a double click and Ctrl+wheel, moved along by a sideways wheel and
	Shift+wheel, and shown whole again by Reset zoom (by mouse, and by Tab and Enter) or another
	range; a click and a plain wheel are what they were, the card's height what it was. The zoom
	kept as the settings are taken up again and the page hidden and shown, and gone on another
	dashboard. A timeline the same, briefly; two fingers and a double tap on a phone's width.
	Screenshots of the zoomed dashboard in each theme, wide and on a phone."""
	page = T.page(viewport={'width': 1366, 'height': 640}, allow=[(404, r'^/api/v1/admin/file$')])
	page.goto(BASE + '/#/admin')
	expect(page.get_by_role('heading', name='Overview')).to_be_visible()
	wave = Wave()
	try:
		save_file(page, CHARTS, charts(T.profile, RANGES))
		settled = Settled(page)
		page.goto(BASE + '/#/tab/charts')
		page.evaluate(WHEELS)
		settled.wait()
		load = page.get_by_role('region', name='Load', exact=True)
		chart = load.get_by_role('img')
		reset = load.get_by_role('button', name='Reset zoom')
		tip = load.locator('.chart-tip')
		expect(chart).to_have_attribute('aria-label', re.compile(r'^Last 10 min: CPU \d'))
		expect(reset).to_be_hidden()
		height = load.bounding_box()['height']

		# A click zooms nothing: the double click after it, at the newest point, comes twice as close
		# to all of it. (A service just started has its last minute or so: the zoom keeps to it.)
		page.mouse.click(*at(chart, 0.3))
		page.mouse.dblclick(*at(chart, 0.999))
		expect(chart).to_have_attribute('aria-label', re.compile(r'^5 min of 10 min: CPU \d'))
		expect(reset).to_be_visible()
		check(abs(load.bounding_box()['height'] - height) < 0.5, f'Reset zoom moved the card: {height} px, now {load.bounding_box()["height"]}')

		# Its right edge reads the newest point; Shift+wheel moves along into the past (a minute and
		# more: nothing there, or older), a sideways wheel back.
		page.mouse.move(*at(chart, 0.999))
		until(page, lambda: age_of(tip) is not None and age_of(tip) <= 5, 'the right edge to read the newest point')
		page.keyboard.down('Shift')
		page.mouse.wheel(0, -300)
		page.keyboard.up('Shift')
		until(page, lambda: age_of(tip) is None or age_of(tip) >= 30, 'Shift+wheel to move into the past')
		check(page.evaluate('__wheels.at(-1)') is True, 'Shift+wheel over a zoomed chart went to the page too')
		for _ in range(20):
			page.mouse.wheel(300, 0)
			page.wait_for_timeout(100)
			if age_of(tip) is not None and age_of(tip) <= 5:
				break
		until(page, lambda: age_of(tip) is not None and age_of(tip) <= 5, 'a sideways wheel to move back to the newest point')
		check(page.evaluate('__wheels.at(-1)') is True, 'a sideways wheel over a zoomed chart went to the page too')
		expect(chart).to_have_attribute('aria-label', re.compile(r'^5 min of 10 min: CPU \d'))

		# Ctrl+wheel closer under the pointer, and the page not zoomed with it.
		page.mouse.move(*at(chart, 0.5))
		page.keyboard.down('Control')
		page.mouse.wheel(0, -200)
		page.keyboard.up('Control')
		until(page, lambda: (span_of(chart.get_attribute('aria-label')) or 600) < 300, 'Ctrl+wheel to come closer')
		check(page.evaluate('__wheels.at(-1)') is True, 'Ctrl+wheel over a chart went to the page too')
		# Out again past all of it: shown whole.
		page.keyboard.down('Control')
		for _ in range(6):
			page.mouse.wheel(0, 200)
		page.keyboard.up('Control')
		expect(chart).to_have_attribute('aria-label', re.compile(r'^Last 10 min: '))
		expect(reset).to_be_hidden()

		# A drag: its band while it goes, the part it went over once let go.
		page.mouse.move(*at(chart, 0.2))
		page.mouse.down()
		page.mouse.move(*at(chart, 0.5), steps=6)
		expect(load.locator('.zoom-band')).to_be_visible()
		shot(page, '24-zoom-selecting', full=False)
		page.mouse.up()
		expect(load.locator('.zoom-band')).to_be_hidden()
		expect(chart).to_have_attribute('aria-label', re.compile(r'^3 min of 10 min: '))
		# Let go out of the chart, past its right edge and under it: the half up to that edge.
		x, y = at(chart, 0.5)
		page.mouse.move(x, y)
		page.mouse.down()
		box = chart.bounding_box()
		page.mouse.move(box['x'] + box['width'] + 8, box['y'] + box['height'] + 30, steps=6)
		page.mouse.up()
		until(page, lambda: span_of(chart.get_attribute('aria-label')) in (60, 120), f'a drag let go out of the chart to show the half to its edge: {chart.get_attribute("aria-label")}')
		expect(load.locator('.zoom-band')).to_be_hidden()
		shot(page, '25-zoom-dragged', full=False)

		# Reset zoom by mouse; then by Tab and Enter, the focus going to the range picked.
		reset.click()
		expect(chart).to_have_attribute('aria-label', re.compile(r'^Last 10 min: '))
		expect(reset).to_be_hidden()
		page.mouse.dblclick(*at(chart, 0.7))
		expect(reset).to_be_visible()
		own = load.get_by_role('radio', name='10 min', exact=True)
		own.focus()
		page.keyboard.press('Tab')
		expect(reset).to_be_focused()
		page.keyboard.press('Enter')
		expect(chart).to_have_attribute('aria-label', re.compile(r'^Last 10 min: '))
		expect(own).to_be_focused()

		# Kept as the settings are taken up again, and through the page hidden and shown.
		page.mouse.dblclick(*at(chart, 0.999))
		expect(chart).to_have_attribute('aria-label', re.compile(r'^5 min of 10 min: '))
		save_file(page, CHARTS, charts(T.profile, RANGES, title='Charts again'))
		expect(page.get_by_role('tab', name='Charts again')).to_be_visible()
		settled.wait()
		expect(chart).to_have_attribute('aria-label', re.compile(r'^5 min of 10 min: CPU \d'))
		expect(reset).to_be_visible()
		page.evaluate(HIDE)
		expect(chart).to_have_attribute('aria-label', re.compile(r'^5 min of 10 min: CPU, no readings yet'))
		page.evaluate(SHOW)
		expect(chart).to_have_attribute('aria-label', re.compile(r'^5 min of 10 min: CPU \d'))

		# Another range: shown whole; zoomed, the long range too, its moments under it.
		with page.expect_response(history_of('charts/load', '1h')) as got:
			load.get_by_role('radio', name='1 h', exact=True).click()
		check(got.value.status == 200, f'1 h answered {got.value.status}')
		expect(chart).to_have_attribute('aria-label', re.compile(r'^Last 1 h: CPU \d'))
		expect(reset).to_be_hidden()
		page.mouse.dblclick(*at(chart, 0.999))
		expect(chart).to_have_attribute('aria-label', re.compile(r'^30 min of 1 h: CPU \d'))
		own.click()
		expect(chart).to_have_attribute('aria-label', re.compile(r'^Last 10 min: CPU \d'))
		expect(reset).to_be_hidden()

		# A plain wheel scrolls the page, zoomed or not, and zooms nothing.
		page.mouse.dblclick(*at(chart, 0.5))
		expect(chart).to_have_attribute('aria-label', re.compile(r'^5 min of 10 min: '))
		before = page.evaluate('scrollY')
		wheel_until(page, at(chart, 0.5), lambda: page.evaluate('scrollY') > before, 'a plain wheel over a zoomed chart to scroll the page')
		check(page.evaluate('__wheels.at(-1)') is False, 'a plain wheel over a chart was taken from the page')
		expect(chart).to_have_attribute('aria-label', re.compile(r'^5 min of 10 min: '))

		# Another dashboard and back: shown whole.
		page.get_by_role('tab', name='Overview').click()
		expect(page.get_by_role('meter', name='CPU')).to_be_visible()
		page.get_by_role('tab', name='Charts again').click()
		expect(chart).to_have_attribute('aria-label', re.compile(r'^Last 10 min: CPU \d'))
		expect(reset).to_be_hidden()

		# The timeline: a drag, a double click, Reset zoom, another range.
		power = page.get_by_role('region', name='Rack power', exact=True)
		bar = power.get_by_role('img')
		power.scroll_into_view_if_needed()
		expect(bar).to_have_attribute('aria-label', re.compile(r'^Last 10 min: On line'))
		page.mouse.move(*at(bar, 0.5))
		page.mouse.down()
		page.mouse.move(*at(bar, 1.0), steps=6)
		page.mouse.up()
		expect(bar).to_have_attribute('aria-label', re.compile(r'^5 min of 10 min: '))
		page.mouse.dblclick(*at(bar, 0.6))
		expect(bar).to_have_attribute('aria-label', re.compile(r'^3 min of 10 min: '))
		shot(page, '26-zoom-timeline', full=False)
		power.get_by_role('button', name='Reset zoom').click()
		expect(bar).to_have_attribute('aria-label', re.compile(r'^Last 10 min: '))
		expect(power.get_by_role('button', name='Reset zoom')).to_be_hidden()
		page.mouse.dblclick(*at(bar, 0.6))
		expect(bar).to_have_attribute('aria-label', re.compile(r'^5 min of 10 min: '))
		with page.expect_response(history_of('charts/power', '1h')) as got:
			power.get_by_role('radio', name='1 h', exact=True).click()
		check(got.value.status == 200, f'the timeline\'s 1 h answered {got.value.status}')
		expect(bar).to_have_attribute('aria-label', re.compile(r'^Last 1 h: '))
		expect(power.get_by_role('button', name='Reset zoom')).to_be_hidden()
		power.get_by_role('radio', name='10 min', exact=True).click()

		# A graph without ranges to pick: from Reset zoom the focus goes to the chart itself, not nowhere.
		plain = page.get_by_role('region', name='Plain', exact=True)
		plain.scroll_into_view_if_needed()
		plain_chart = plain.get_by_role('img')
		expect(plain.get_by_role('radio')).to_have_count(0)
		expect(plain_chart).to_have_attribute('aria-label', re.compile(r'^Last 10 min: CPU \d'))
		page.mouse.dblclick(*at(plain_chart, 0.5))
		expect(plain_chart).to_have_attribute('aria-label', re.compile(r'^5 min of 10 min: '))
		back = plain.get_by_role('button', name='Reset zoom')
		back.focus()
		page.keyboard.press('Enter')
		expect(back).to_be_hidden()
		expect(plain_chart).to_have_attribute('aria-label', re.compile(r'^Last 10 min: '))
		expect(plain_chart).to_be_focused()

		zoom_touch(T)
		zoom_shots(T)
	finally:
		wave.end()
		delete_file(page, CHARTS)


def touch(cdp, kind, points):
	cdp.send('Input.dispatchTouchEvent', {'type': kind, 'touchPoints': [{'x': x, 'y': y, 'id': i} for i, (x, y) in enumerate(points)]})


def zoom_touch(T):
	"""On a phone's width, by touch (as Chromium's DevTools give it, not a hand): one finger reads a
	value and zooms nothing; two fingers spread come closer around their middle, and the one left
	when the other lifts reads nothing; a double tap twice as close."""
	page = T.page(viewport=PHONE, is_mobile=True, has_touch=True, device_scale_factor=2)
	settled = Settled(page)
	page.goto(BASE + '/#/tab/charts')
	settled.wait()
	load = page.get_by_role('region', name='Load', exact=True)
	chart = load.get_by_role('img')
	expect(chart).to_have_attribute('aria-label', re.compile(r'^Last 10 min: CPU \d'))
	chart.scroll_into_view_if_needed()
	cdp = page.context.new_cdp_session(page)
	# One finger across: the value read, nothing zoomed.
	x0, y = at(chart, 0.3)
	touch(cdp, 'touchStart', [(x0, y)])
	for k in range(1, 6):
		touch(cdp, 'touchMove', [(x0 + 12 * k, y)])
	expect(load.locator('.chart-tip')).to_be_visible()
	touch(cdp, 'touchEnd', [])
	expect(chart).to_have_attribute('aria-label', re.compile(r'^Last 10 min: '))
	# Two fingers spread three times as far apart around the middle.
	(a, y), (b, _) = at(chart, 0.4), at(chart, 0.6)
	touch(cdp, 'touchStart', [(a, y), (b, y)])
	mid = (a + b) / 2
	for k in range(1, 7):
		half = (b - a) / 2 * (1 + 2 * k / 6)
		touch(cdp, 'touchMove', [(mid - half, y), (mid + half, y)])
	touch(cdp, 'touchEnd', [])
	expect(chart).to_have_attribute('aria-label', re.compile(r'^3 min of 10 min: '))
	expect(load.get_by_role('button', name='Reset zoom')).to_be_visible()
	load.get_by_role('button', name='Reset zoom').tap()
	expect(chart).to_have_attribute('aria-label', re.compile(r'^Last 10 min: '))
	# One of two fingers lifted while the other stays and moves, which DevTools' touch points can't
	# say (they lift all at once), so by pointer events made here, near the newest points (a service
	# just started has no others): the one left reads no value on its way and moves nothing; once it
	# is up too, a finger reads again.
	fingers = """(wrap, [steps, y]) => {
		for (const [type, id, x] of steps) wrap.dispatchEvent(new PointerEvent(type, { pointerId: id, pointerType: 'touch', clientX: x, clientY: y, bubbles: true, cancelable: true }));
	}"""
	wrap = load.locator('.chart-wrap')
	tip = load.locator('.chart-tip')
	(a, y), (b, _) = at(chart, 0.90), at(chart, 0.98)
	wrap.evaluate(fingers, [[['pointerdown', 901, a], ['pointerdown', 902, b], ['pointermove', 901, a - 10], ['pointermove', 902, b + 10], ['pointerup', 902, b + 10]], y])
	pinched = chart.get_attribute('aria-label')
	check(re.match(r'^\d min of 10 min: ', pinched or ''), f'two fingers made here pinched nothing: {pinched}')
	wrap.evaluate(fingers, [[['pointermove', 901, a], ['pointermove', 901, a + 10], ['pointermove', 901, a + 20]], y])
	expect(tip).to_be_hidden()
	now = chart.get_attribute('aria-label')
	check(span_of(now) == span_of(pinched), f'the finger left after a pinch moved the chart: {pinched} → {now}')
	wrap.evaluate(fingers, [[['pointerup', 901, a + 20], ['pointerdown', 903, b - 6], ['pointermove', 903, b - 4]], y])
	expect(tip).to_be_visible()
	wrap.evaluate(fingers, [[['pointerup', 903, b - 4]], y])
	wrap.dispatch_event('pointerleave')
	expect(tip).to_be_hidden()
	load.get_by_role('button', name='Reset zoom').tap()
	expect(chart).to_have_attribute('aria-label', re.compile(r'^Last 10 min: '))
	# A double tap.
	x, y = at(chart, 0.5)
	for _ in range(2):
		touch(cdp, 'touchStart', [(x, y)])
		touch(cdp, 'touchEnd', [])
		page.wait_for_timeout(60)
	expect(chart).to_have_attribute('aria-label', re.compile(r'^5 min of 10 min: '))
	page.close()


def zoom_shots(T):
	"""The charts' dashboard zoomed, each chart differently, in each theme: wide (1920) and on a phone (390)."""
	for theme in THEMES:
		for name, viewport, extra in [('wide', {'width': 1920, 'height': 1080}, {}), ('phone', PHONE, {'is_mobile': True, 'has_touch': True, 'device_scale_factor': 2})]:
			page = T.page(viewport=viewport, **extra)
			page.add_init_script(f"localStorage.setItem('elamon.theme', JSON.stringify('{theme}'))")
			settled = Settled(page)
			page.goto(BASE + '/#/tab/charts')
			settled.wait()
			# Each live, its readings in.
			for label, read in [('Load', 'CPU'), ('Memory', 'RAM'), ('Wave', 'Wave')]:
				expect(page.get_by_role('region', name=label, exact=True).get_by_role('img')).to_have_attribute('aria-label', re.compile(rf'^Last [^:]+: {read} \d'))
			expect(page.get_by_role('region', name='Rack power', exact=True).get_by_role('img')).to_have_attribute('aria-label', re.compile(r'^Last 10 min: (On|No)'))
			# The fixed scale's graph on its last hour, its newest minutes picked out by a drag.
			load = page.get_by_role('region', name='Load', exact=True)
			with page.expect_response(history_of('charts/load', '1h')):
				load.get_by_role('radio', name='1 h', exact=True).click()
			img = load.get_by_role('img')
			expect(img).to_have_attribute('aria-label', re.compile(r'^Last 1 h: CPU \d'))
			page.mouse.move(*at(img, 0.9))
			page.mouse.down()
			page.mouse.move(*at(img, 1.0), steps=4)
			# Its band on the way, the card alone.
			load.screenshot(path=str(SHOTS / f'28-zoom-band-{name}-{theme}.png'), animations='disabled')
			page.mouse.up()
			expect(load.get_by_role('button', name='Reset zoom')).to_be_visible()
			# Two series, and a gap, live: their newest half (a service just started has a minute or two).
			for label, share in [('Memory', 0.999), ('Wave', 0.999)]:
				card = page.get_by_role('region', name=label, exact=True)
				img = card.get_by_role('img')
				img.scroll_into_view_if_needed()
				page.mouse.dblclick(*at(img, share))
				expect(card.get_by_role('button', name='Reset zoom')).to_be_visible()
			power = page.get_by_role('region', name='Rack power', exact=True)
			power.get_by_role('img').scroll_into_view_if_needed()
			page.mouse.dblclick(*at(power.get_by_role('img'), 0.999))
			expect(power.get_by_role('button', name='Reset zoom')).to_be_visible()
			# The pointer off the charts: nothing read.
			page.mouse.move(1, 1)
			page.evaluate('scrollTo(0, 0)')
			shot(page, f'27-zoom-{name}-{theme}')
			# Its stream with it: the service holds four of a browser's, and those it ended, open still,
			# would take one another's place again and again.
			page.close()


def kv(page):
	"""The admin panel's labels and values, the first of each label."""
	return page.evaluate("""() => {
		const out = {};
		for (const dt of document.querySelectorAll('main dl dt')) if (!(dt.textContent in out)) out[dt.textContent] = dt.nextElementSibling ? dt.nextElementSibling.textContent : null;
		return out;
	}""")


def test_admin(T):
	"""The overview; a second browser paired from the page's own code as monitor, its role changed,
	then revoked: it is back at pairing on its next request."""
	a = T.page()
	a.goto(BASE + '/#/admin')
	expect(a.get_by_role('heading', name='Overview')).to_be_visible()
	# The service's own version, whatever it is.
	version = elamond('--version').split()[-1]
	expect(a.get_by_text(version, exact=True)).to_be_visible()
	values = kv(a)
	check(values.get('Version') == version, f'the overview says version {values.get("Version")}')
	check(values.get('Certificate') == colon(T.hello['fingerprint']), f'the overview says the certificate {values.get("Certificate")}')
	check(values.get('Name') == 'Test computer', f'the overview names {values.get("Name")}')
	shot(a, '08-admin-overview')

	a.goto(BASE + '/#/admin/pairing')
	a.get_by_role('combobox', name='Role').select_option('monitor')
	a.get_by_role('button', name='Make a code').click()
	code = a.get_by_label(re.compile(r'^The code: '))
	expect(code).to_be_visible()
	digits = re.sub(r'\D', '', code.get_attribute('aria-label'))
	check(len(digits) == 6, f'the page shows no six-digit code: {digits}')
	expect(a.get_by_text('Made from this page.')).to_be_visible()
	expect(a.get_by_text('Nobody has given the code yet.')).to_be_visible()
	shot(a, '09-admin-pairing')

	b = T.page(state=False, allow=[(401, r'^/api/v1/(ui|stream(/.*)?)$')])
	b.goto(BASE + '/')
	b.get_by_label('Code from the computer').fill(digits)
	b.get_by_label('Name of this browser (optional)').fill('Second browser')
	b.get_by_role('button', name='Pair', exact=True).click()
	expect(b.get_by_role('status').filter(has_text='Confirm on the computer')).to_be_visible()
	ask = a.get_by_role('heading', name=re.compile(r'^Let Second browser( from \S+)? in\?$'))
	expect(ask).to_be_visible()
	shot(a, '10-admin-ask')
	a.get_by_role('button', name='Allow').click()
	expect(b.get_by_role('tablist', name='Dashboards')).to_be_visible()
	expect(b.get_by_label(ROLE.format('Monitor'))).to_be_visible()

	a.goto(BASE + '/#/admin/clients')
	card = a.get_by_role('article').filter(has=a.get_by_role('heading', name='Second browser', exact=True))
	expect(card).to_be_visible()
	card.get_by_role('combobox', name='Role of Second browser').select_option('operate')
	card.get_by_role('button', name='Apply').click()
	expect(a.get_by_text('Changed 1 client.')).to_be_visible()
	second = [c for c in api(a, '/api/v1/admin/clients')['clients'] if c['name'] == 'Second browser']
	check(len(second) == 1 and second[0]['role'] == 'operate' and second[0]['kind'] == 'web', f'the second browser isn\'t one of kind web, operate: {second}')
	# Its open stream got the new ui at once.
	expect(b.get_by_label(ROLE.format('Operate'))).to_be_visible()
	shot(a, '11-admin-clients')

	card.get_by_role('button', name='Revoke').click()
	sure = a.get_by_role('dialog').filter(has_text='Revoke Second browser?')
	expect(sure).to_be_visible()
	sure.get_by_role('button', name='Revoke').click()
	expect(a.get_by_text('Revoked 1 client.')).to_be_visible()
	check(not [c for c in api(a, '/api/v1/admin/clients')['clients'] if c['name'] == 'Second browser'], 'the second browser is still paired')
	# Its next request (another tab) takes it back to pairing, if its stream ending hasn't already.
	try:
		b.get_by_role('tab', name='Control').click(timeout=3000)
	except Exception:
		pass
	expect(b.get_by_role('heading', name='Pair this browser')).to_be_visible()
	shot(b, '12-revoked-back-to-pairing')


BROKEN = """[dashboards.pagetest]
title = "Page test
icon = "rocket"
"""


def fixed(profile):
	return f"""[dashboards.pagetest]
title = "Page test"
icon = "rocket"

[[dashboards.pagetest.widgets]]
id = "load"
type = "value"
value = "cpu.usage"
label = "Test load"

[profiles.{profile}]
dashboards = ["overview", "processes", "sensors", "control", "pagetest"]
"""


STAMP = """
[actions.stamp]
name = "Stamp"
command = ["echo", "stamped by the page"]
confirm = false

[[dashboards.pagetest.widgets]]
id = "stamp"
type = "button"
action = "stamp"
label = "Stamp"
"""

DROPIN = 'elamond.d/test-page.toml'


def editor_of(page, name):
	return page.get_by_label(f'The text of {name}')


def test_files(T):
	"""A new drop-in: broken, its mistake by its line and the save refused; sound, saved and taken
	up (a new tab); an action and its button added and run from the dashboard; the backup restored;
	elamond.toml, from Nix, read-only with its reason."""
	# A new file isn't there to read until it is saved: 404.
	page = T.page(allow=[(404, r'^/api/v1/admin/file$'), (422, r'^/api/v1/admin/file/save$'), (403, r'^/api/v1/admin/file/save$')])
	page.goto(BASE + '/#/admin/files')
	page.get_by_label('Name', exact=True).fill('test-page')
	expect(page.get_by_text(f'It will be {DROPIN}.')).to_be_visible()
	page.get_by_role('button', name='Create').click()
	text = editor_of(page, DROPIN)
	expect(text).to_be_editable()
	expect(page.get_by_text('New: not written yet.')).to_be_visible()

	text.fill(BROKEN)
	expect(page.get_by_text('1 mistake.', exact=True)).to_be_visible()
	expect(page.get_by_role('button').filter(has_text=f'{DROPIN}:2')).to_be_visible()
	shot(page, '13-files-mistake')
	page.get_by_role('button', name='Save', exact=True).click()
	expect(page.get_by_text('The settings with this change don\'t parse (1 mistake): nothing was written.')).to_be_visible()
	check(not (CFG / DROPIN).exists(), f'{DROPIN} was written though the settings with it don\'t parse')

	first = fixed(T.profile)
	text.fill(first)
	expect(page.get_by_text('The settings with this text are sound.')).to_be_visible()
	page.get_by_role('button', name='Save', exact=True).click()
	expect(page.get_by_text(re.compile(r'^Saved; the service took the settings up \(generation \d+\)\.$')).first).to_be_visible()
	check((CFG / DROPIN).read_text() == first, f'{DROPIN} on disk isn\'t what was saved')
	shot(page, '14-files-saved')
	page.goto(BASE + '/#/')
	expect(page.get_by_role('tab', name='Page test')).to_be_visible()

	# An action and a button for it, written from the page, run from the dashboard.
	page.goto(BASE + f'/#/admin/files/{DROPIN.replace("/", "%2F")}')
	expect(text).to_have_value(first)
	text.fill(first + STAMP)
	expect(page.get_by_text('The settings with this text are sound.')).to_be_visible()
	# The save itself, not its words: those of the first save may still be on the page in its note.
	with page.expect_response(lambda r: urlsplit(r.url).path == '/api/v1/admin/file/save') as saved:
		page.get_by_role('button', name='Save', exact=True).click()
	check(saved.value.status == 200, f'saving the action and its button answered {saved.value.status}: {saved.value.text()[:300]}')
	check((CFG / DROPIN).read_text() == first + STAMP, f'{DROPIN} on disk isn\'t what was saved the second time')
	page.goto(BASE + '/#/tab/pagetest')
	stamp = page.get_by_role('button', name='Stamp', exact=True)
	expect(stamp).to_be_enabled()
	stamp.click()
	outcome = page.get_by_role('button', name='Stamp: Done')
	expect(outcome).to_be_visible()
	outcome.click()
	expect(page.get_by_role('dialog', name='Stamp', exact=True)).to_contain_text('stamped by the page')
	shot(page, '15-files-new-action', full=False)
	page.get_by_role('dialog', name='Stamp', exact=True).get_by_role('button', name='Close').click()

	# Back to the backup: the text saved first, the action gone.
	page.goto(BASE + f'/#/admin/files/{DROPIN.replace("/", "%2F")}')
	expect(text).to_have_value(first + STAMP)
	backups = page.get_by_role('button', name='Restore')
	expect(backups).to_have_count(1)
	backups.click()
	sure = page.get_by_role('dialog').filter(has_text='Restore this backup?')
	sure.get_by_role('button', name='Restore').click()
	expect(page.get_by_text(re.compile(r'^Restored; the service took the settings up')).first).to_be_visible()
	expect(text).to_have_value(first)
	check((CFG / DROPIN).read_text() == first, f'{DROPIN} on disk isn\'t the backup')
	check(not [a for a in ui(page)['actions'] if a['id'] == 'stamp'], 'the action is still there after restoring the backup')

	# The main file, from "Nix": read-only, its reason said, no Save; the service refuses it too.
	page.goto(BASE + '/#/admin/files/elamond.toml')
	main = editor_of(page, 'elamond.toml')
	expect(main).to_have_value(re.compile(r'^#:schema|^# Settings', re.M))
	expect(main).not_to_be_editable()
	expect(page.get_by_text(re.compile(r'^Read-only: .+\.$'))).to_be_visible()
	expect(page.get_by_role('button', name='Save', exact=True)).to_be_hidden()
	shot(page, '16-files-main-read-only')
	f = api(page, '/api/v1/admin/file?name=elamond.toml')
	check(not f['writable'] and f['why'], f'elamond.toml is writable from the page: {f}')
	r = fetch(page, '/api/v1/admin/file/save', 'POST', {'name': 'elamond.toml', 'text': f['text'] + '\n', 'base': f['hash']})
	check(r['status'] == 403 and r['json'] and r['json'].get('error') == 'read_only', f'saving elamond.toml answered {r["status"]} {r["text"]}')


def save_file(page, name, text):
	"""Saves `text` as the drop-in `name` through the admin API, as the page would; its new hash."""
	f = fetch(page, f'/api/v1/admin/file?name={name}')
	base = f['json']['hash'] if f['status'] == 200 else None
	return api(page, '/api/v1/admin/file/save', 'POST', {'name': name, 'text': text, 'base': base})['hash']


def test_races(T):
	"""Two browsers at one file: a restore, a rename and a delete the other browser's write came
	before say so and read the file again, with no offer to write over it (G144); a rename onto a
	file there is said as such; Ctrl+S twice writes once, without a conflict with itself (G145)."""
	name = 'elamond.d/race.toml'
	a = T.page(allow=[(409, r'^/api/v1/admin/file/(restore|rename)$')])
	b = T.page(allow=[(404, r'^/api/v1/admin/file$')])
	b.goto(BASE + '/#/admin')
	expect(b.get_by_role('heading', name='Overview')).to_be_visible()
	save_file(b, name, '# one\n')
	save_file(b, name, '# two\n')
	save_file(b, 'elamond.d/race-too.toml', '# taken\n')
	a.goto(BASE + f'/#/admin/files/{name.replace("/", "%2F")}')
	text = editor_of(a, name)
	expect(text).to_have_value('# two\n')
	expect(a.get_by_role('button', name='Restore')).to_have_count(1)
	# The other browser writes; this one, not knowing, restores the backup: refused, read again.
	save_file(b, name, '# three\n')
	a.get_by_role('button', name='Restore').click()
	a.get_by_role('dialog').filter(has_text='Restore this backup?').get_by_role('button', name='Restore').click()
	expect(a.get_by_text('The file changed on disk since it was read here: nothing was done, and it is read again.')).to_be_visible()
	expect(text).to_have_value('# three\n')
	expect(a.get_by_role('button', name='Save mine over it')).to_have_count(0)
	check(T_file(name) == '# three\n', 'the restore wrote over the other browser\'s change')
	# Renamed onto a file there already.
	a.get_by_role('button', name='Rename').click()
	box = a.get_by_role('dialog')
	box.get_by_label('Name', exact=True).fill('race-too')
	box.get_by_role('button', name='Rename').click()
	expect(a.get_by_text('elamond.d/race-too.toml is there already.')).to_be_visible()
	expect(a.get_by_role('button', name='Save mine over it')).to_have_count(0)
	# Ctrl+S twice: one write, no conflict with itself.
	saves = []
	a.on('request', lambda r: r.method == 'POST' and urlsplit(r.url).path == '/api/v1/admin/file/save' and saves.append(r))
	text.fill('# four\n')
	text.press('Control+s')
	text.press('Control+s')
	expect(a.get_by_text(re.compile(r'^Saved; the service took the settings up')).first).to_be_visible()
	a.wait_for_timeout(500)
	expect(a.get_by_role('alert').filter(has_text='changed on disk')).to_have_count(0)
	check(len(saves) == 1, f'{len(saves)} writes for Ctrl+S twice')
	check(T_file(name) == '# four\n', 'the text wasn\'t written')
	for n in (name, 'elamond.d/race-too.toml'):
		f = api(a, f'/api/v1/admin/file?name={n}')
		api(a, '/api/v1/admin/file/delete', 'POST', {'name': n, 'base': f['hash']})


def T_file(name):
	return (CFG / name).read_text()


def test_control(T):
	"""Control held off from the page; a save is then refused (writes_off); `elamond control on`
	at the computer, and the save goes."""
	page = T.page(allow=[(403, r'^/api/v1/admin/file/save$')])
	page.goto(BASE + '/#/admin/control')
	expect(page.get_by_text('Control is on.')).to_be_visible()
	try:
		page.get_by_role('button', name='Turn control off').click()
		sure = page.get_by_role('dialog').filter(has_text='Turn control off?')
		sure.get_by_role('button', name='Turn control off').click()
		expect(page.get_by_text(re.compile(r'Control is off: held off \(elamond control off\), since '))).to_be_visible()
		expect(page.get_by_text('elamond control on', exact=True)).to_be_visible()
		shot(page, '17-control-off')
		state = api(page, '/api/v1/admin/state')
		check(not state['control']['enabled'] and state['control']['off_reason'] == 'held_off', f'control isn\'t held off: {state["control"]}')
		# Said on Processes too, whose only actions are its rows' (G176).
		page.goto(BASE + '/#/tab/processes')
		expect(page.get_by_role('note').filter(has_text='elamond control on')).to_be_visible()

		page.goto(BASE + f'/#/admin/files/{DROPIN.replace("/", "%2F")}')
		expect(page.get_by_text('Control is held off at the computer: nothing can be saved until it is on again there (elamond control on).')).to_be_visible()
		text = editor_of(page, DROPIN)
		expect(text).to_be_editable()
		before = (CFG / DROPIN).read_text()
		text.fill(before + '# held off\n')
		page.get_by_role('button', name='Save', exact=True).click()
		expect(page.get_by_text(re.compile(r'^Control is held off at the computer \(elamond control off\): nothing is written'))).to_be_visible()
		check((CFG / DROPIN).read_text() == before, f'{DROPIN} was written with control held off')
		shot(page, '18-control-save-refused')

		elamond('control', 'on')
		until(page, lambda: api(page, '/api/v1/admin/state')['control']['enabled'], 'control on after elamond control on')
		page.get_by_role('button', name='Save', exact=True).click()
		expect(page.get_by_text(re.compile(r'^Saved; the service took the settings up')).first).to_be_visible()
		check((CFG / DROPIN).read_text() == before + '# held off\n', f'{DROPIN} wasn\'t written once control was on')
	finally:
		# Never left held off for the scenarios after, whatever failed.
		elamond('control', 'on')


def cells(page):
	"""The editor's widgets, as its canvas names them, in order."""
	return page.get_by_role('list').first.get_by_role('listitem').evaluate_all('els => els.map((e) => e.getAttribute("aria-label"))')


def add_widget(page, label):
	page.get_by_role('button', name='Add widget').click()
	dialog = page.get_by_role('dialog', name='Add a widget')
	expect(dialog).to_be_visible()
	dialog.get_by_role('button', name=re.compile(rf'^{label}\s+{label.lower()}\b')).click()
	expect(dialog).to_be_hidden()


def test_editor(T):
	"""A new dashboard of a gauge, a value and a button for the confirm action, made from forms:
	reordered and widened by keyboard, a tab of this browser's, saved and shown in that order. A
	standard dashboard's title changed, and back to the files. The new one deleted."""
	page = T.page(allow=[(404, r'^/api/v1/admin/preview$'), (422, r'^/api/v1/admin/preview$')], viewport={'width': 1440, 'height': 1000})
	page.goto(BASE + '/#/edit')
	expect(page.get_by_role('heading', name='New dashboard')).to_be_visible()
	page.get_by_label('Id', exact=True).fill('made')
	page.get_by_label('Title', exact=True).fill('Made in the page')
	tab = page.get_by_label(re.compile(r'^Add it to the tabs of '))
	tab.check()
	page.get_by_role('button', name='Make it').click()
	expect(page.get_by_role('heading', name=re.compile(r'^New: Made in the page'))).to_be_visible()

	add_widget(page, 'Gauge')
	add_widget(page, 'Value')
	add_widget(page, 'Button')
	# The button's form is open: it runs the confirm action.
	action = page.get_by_role('combobox', name=re.compile(r'^Action'))
	action.fill('greet')
	option = page.get_by_role('option', name=re.compile(r'^greet\b'))
	if option.count():
		option.first.dispatch_event('pointerdown')
	expect(action).to_have_value('greet')
	names = cells(page)
	check([n.split(',')[0] for n in names] == ['CPU', 'Uptime', 'Run'], f'the widgets added are {names}')

	# By keyboard: the button up twice, the value one column wider.
	page.get_by_role('listitem', name=re.compile(r'^Run, ')).focus()
	page.keyboard.press('Alt+ArrowUp')
	page.keyboard.press('Alt+ArrowUp')
	until(page, lambda: [n.split(',')[0] for n in cells(page)] == ['Run', 'CPU', 'Uptime'], 'the button moved first by Alt+Up')
	# One taken out can be put back while nothing else moved; after a move, not (G149).
	page.get_by_role('listitem', name=re.compile(r'^CPU, ')).focus()
	page.keyboard.press('Delete')
	expect(page.get_by_role('button', name='Put it back')).to_be_visible()
	page.get_by_role('button', name='Put it back').click()
	until(page, lambda: [n.split(',')[0] for n in cells(page)] == ['Run', 'CPU', 'Uptime'], 'the gauge back in its place')
	page.get_by_role('listitem', name=re.compile(r'^CPU, ')).focus()
	page.keyboard.press('Delete')
	page.get_by_role('listitem', name=re.compile(r'^Uptime, ')).focus()
	page.keyboard.press('Alt+ArrowUp')
	expect(page.get_by_role('button', name='Put it back')).to_have_count(0)
	until(page, lambda: [n.split(',')[0] for n in cells(page)] == ['Uptime', 'Run'], 'the value moved up')
	page.keyboard.press('Alt+ArrowDown')
	until(page, lambda: [n.split(',')[0] for n in cells(page)] == ['Run', 'Uptime'], 'the value back down')
	add_widget(page, 'Gauge')
	page.get_by_role('listitem', name=re.compile(r'^CPU, ')).focus()
	page.keyboard.press('Alt+ArrowUp')
	until(page, lambda: [n.split(',')[0] for n in cells(page)] == ['Run', 'CPU', 'Uptime'], 'the gauge in again')
	uptime = page.get_by_role('listitem', name=re.compile(r'^Uptime, '))
	before = uptime.get_attribute('aria-label')
	uptime.focus()
	page.keyboard.press('Alt+ArrowRight')
	expect(page.get_by_role('listitem', name=re.compile(r'^Uptime, .*, 3 wide$'))).to_be_visible()
	check(before.endswith(', 2 wide'), f'the value started {before}')
	# The tab of this browser's profile, from the form before: the last of its tabs, and the one change
	# its profile's form has.
	tabs = page.get_by_role('combobox', name=re.compile(r'^Dashboards, item \d+$'), include_hidden=True)
	expect(tabs.last).to_have_value('made')
	# The service's preview of the draft, drawn in its cells with the readings now.
	expect(page.get_by_role('listitem', name=re.compile(r'^CPU, '))).to_contain_text(re.compile(r'\d+\s*%'))
	expect(page.get_by_role('listitem', name=re.compile(r'^Uptime, ')).get_by_role('region', name='Uptime', exact=True)).to_contain_text(re.compile(r'\d+ (d|h|min|s)\b'))
	shot(page, '19-editor-new')
	page.get_by_role('button', name='Save', exact=True).click()
	expect(page.get_by_text(re.compile(r'^Saved; the service took it up \(generation \d+\)\.$'))).to_be_visible()

	u = ui(page)
	check('made' in u['tabs'], f'the new dashboard isn\'t among the tabs: {u["tabs"]}')
	made = [d for d in u['dashboards'] if d['id'] == 'made'][0]
	types = [w['type'] for w in made['widgets']]
	check(types == ['button', 'gauge', 'value'], f'the widgets in ui are {types}')
	check(made['widgets'][0].get('action') == 'greet', f'the button runs {made["widgets"][0].get("action")}')
	check(made['widgets'][2].get('span') == 3, f'the value is {made["widgets"][2].get("span")} wide')
	editor_file = (CFG / 'elamond.d/zz-editor.toml').read_text()
	check('[dashboards.made]' in editor_file, f'zz-editor.toml has no [dashboards.made]: {editor_file}')

	page.goto(BASE + '/#/')
	page.get_by_role('tab', name='Made in the page').click()
	dash = page.get_by_role('region', name='Made in the page')
	expect(dash).to_be_visible()
	expect(dash.get_by_role('button', name='Run', exact=True)).to_be_visible()
	expect(dash.get_by_role('meter', name='CPU')).to_have_attribute('aria-valuetext', re.compile(r'\d'))
	order = dash.evaluate("el => [...el.querySelectorAll('.w')].map((w) => [...w.classList].find((c) => /^w-/.test(c) && c !== 'w-body'))")
	check(order == ['w-button', 'w-gauge', 'w-value'], f'the dashboard draws {order}')
	shot(page, '20-editor-saved-dashboard')

	# A standard dashboard's title, overridden, and back to the files.
	page.goto(BASE + '/#/edit/sensors')
	expect(page.get_by_role('heading', name=re.compile(r'^Edit: Sensors'))).to_be_visible()
	title = page.get_by_role('textbox', name=re.compile(r'^Title'))
	expect(title).to_have_value('Sensors')
	title.fill('Sensors, edited')
	page.get_by_role('button', name='Save', exact=True).click()
	expect(page.get_by_text(re.compile(r'^Saved; the service took it up'))).to_be_visible()
	check([d['title'] for d in ui(page)['dashboards'] if d['id'] == 'sensors'] == ['Sensors, edited'], 'the title wasn\'t taken up')
	expect(page.get_by_text(re.compile(r"^From: elamond\.d/dashboards\.toml:\d+ · the editor's file\. The editor's version overrides it\.$"))).to_be_visible()
	page.get_by_role('button', name='Back to the files').click()
	sure = page.get_by_role('dialog', name='Back to the files?')
	sure.get_by_role('button', name='Back to the files').click()
	expect(page.get_by_text(re.compile(r'^Back to the files; the service took it up'))).to_be_visible()
	expect(title).to_have_value('Sensors')
	check([d['title'] for d in ui(page)['dashboards'] if d['id'] == 'sensors'] == ['Sensors'], 'the standard title isn\'t back')
	page.goto(BASE + '/#/')
	expect(page.get_by_role('tab', name='Sensors', exact=True)).to_be_visible()

	# The profile's header emptied: none, the files' own not coming back; Clear goes back to them (G146).
	check(ui(page)['header'] == 'header', f'the test profile\'s header is {ui(page)["header"]}')
	page.goto(BASE + '/#/edit/sensors')
	card = page.locator('details.ed-profile')
	card.locator('summary').click()
	header = card.get_by_role('combobox', name=re.compile(r'^Header'))
	header.fill('')
	page.get_by_role('button', name='Save', exact=True).click()
	expect(page.get_by_text(re.compile(r'^Saved; the service took it up'))).to_be_visible()
	until(page, lambda: ui(page)['header'] is None, 'no header after emptying it')
	card.get_by_role('button', name='Take out Header').click()
	page.get_by_role('button', name='Save', exact=True).click()
	until(page, lambda: ui(page)['header'] == 'header', 'the files\' header back after Clear')

	# The new one deleted, and its tab with it.
	page.goto(BASE + '/#/edit/made')
	page.get_by_role('button', name='Delete', exact=True).click()
	sure = page.get_by_role('dialog', name='Delete this dashboard?')
	sure.get_by_role('button', name='Delete').click()
	expect(page.get_by_role('tablist', name='Dashboards')).to_be_visible()
	expect(page.get_by_role('tab', name='Made in the page')).to_have_count(0)
	u = ui(page)
	check('made' not in u['tabs'] and not [d for d in u['dashboards'] if d['id'] == 'made'], 'the deleted dashboard is still there')


DRAFTS = 'elamond.d/drafts-test.toml'
SAVED = re.compile(r'^Saved; the service took it up')


# The columns of each dashboard drawn, at once as it is in the page (before its own observer of its
# size runs), and those its width there gives: noted by where it is.
LAID_OUT = """() => {
	const { columns } = window.layoutOf;
	window.laidOut = [];
	new MutationObserver((records) => {
		for (const r of records) for (const n of r.addedNodes) {
			if (!(n instanceof Element)) continue;
			for (const d of [...(n.matches('.dashboard') ? [n] : []), ...n.querySelectorAll('.dashboard')]) {
				const grid = d.querySelector('.dash-grid');
				const at = ['.ed-draw', '.ed-mini', '.adm-pv-stage'].find((s) => d.closest(s));
				if (grid && at && d.isConnected) window.laidOut.push([at, Number(getComputedStyle(grid).getPropertyValue('--cols')), columns(d.clientWidth, at === '.ed-draw' ? '4' : 'auto')]);
			}
		}
	}).observe(document.body, { childList: true, subtree: true });
}"""


def test_drawn(T):
	"""What the editor's canvas, its "Add widget" and a file's preview draw is laid out at the width
	it has from the first, not at the window's until its size is noticed (G212)."""
	page = T.page(viewport={'width': 1700, 'height': 1000})

	def noted(at):
		until(page, lambda: page.evaluate('(at) => laidOut.some((x) => x[0] === at)', at), f'a dashboard drawn in {at}')
		wrong = page.evaluate('(at) => laidOut.filter((x) => x[0] === at && x[1] !== x[2])', at)
		check(not wrong, f'drawn in {at} with [columns, not those its width gives]: {wrong}')

	page.goto(BASE + '/#/tab/overview')
	expect(page.get_by_role('tablist', name='Dashboards')).to_be_visible()
	page.evaluate("async () => { window.layoutOf = await import('/web/js/layout.js'); }")
	page.evaluate(LAID_OUT)
	page.evaluate("location.hash = '#/edit/overview'")
	noted('.ed-draw')

	# The service refuses a preview of every example at once where one isn't whole (a switch without
	# its `param`): asked here for those that are.
	def whole(route):
		body = route.request.post_data_json
		examples = body['editor']['dashboards'].get('editor-examples')
		if examples:
			examples['widgets'] = [w for w in examples['widgets'] if w['type'] not in ('toggle', 'select', 'slider', 'timeline')]
		route.continue_(post_data=json.dumps(body))
	page.route('**/api/v1/admin/preview', whole)
	page.get_by_role('button', name='Add widget').click()
	noted('.ed-mini')
	page.unroute('**/api/v1/admin/preview')
	page.get_by_role('dialog').get_by_role('button', name='Close').click()
	page.evaluate("location.hash = '#/admin/files/elamond.d%2Fdashboards.toml'")
	page.get_by_role('button', name='Preview').click()
	noted('.adm-pv-stage')


UNKNOWN = 'elamond.d/unknown-test.toml'
SWITCH = WORK / 'switch'


def test_unknown(T):
	"""A switch, a choice and a slider whose value isn't known can't be pressed (a switch would be set
	on), and can once it is known; again not once it goes. Those whose settings give them no value
	can be used all the while: they show no state, and the switch always sets `on`."""
	page = T.page(allow=[(404, r'^/api/v1/admin/file$')])
	page.goto(BASE + '/#/admin')
	expect(page.get_by_role('heading', name='Overview')).to_be_visible()
	posts = []
	page.on('request', lambda r: r.method == 'POST' and '/api/v1/actions/' in r.url and posts.append(r.post_data_json))
	SWITCH.unlink(missing_ok=True)
	widgets = ''.join(f"""
[[dashboards.unknown.widgets]]
id = "{label.lower().replace(' ', '_')}"
type = "{kind}"
label = "{label}"
{f'value = "{value}"' if value else ''}
action = "{action}"
param = "{param}"
{more}
""" for kind, label, value, action, param, more in [('toggle', 'Lamp', 'lamp.text', 'pick', 'to', 'on = "on"\noff = "off"'), ('select', 'Mode', 'lamp.text', 'pick', 'to', ''), ('slider', 'Level', 'level.now', 'set', 'level', ''),
		# The same with no `value` in the settings.
		('toggle', 'Own lamp', '', 'pick', 'to', 'on = "on"\noff = "off"'), ('select', 'Own mode', '', 'pick', 'to', ''), ('slider', 'Own level', '', 'set', 'level', '')])
	text = f"""[sources.lamp]
kind = "file"
path = "{SWITCH}"
format = "text"
interval = 1

[sources.level]
kind = "file"
path = "{SWITCH}.level"
format = "json"
interval = 1

[actions.pick]
name = "Pick"
command = ["echo", "picked"]
confirm = false

[actions.pick.params.to]
choices = ["on", "off"]
default = "on"

[actions.set]
name = "Set"
command = ["echo", "set"]
confirm = false

[actions.set.params.level]
range = [0, 10]
default = 0

[dashboards.unknown]
title = "Unknown"
{widgets}

[profiles.{T.profile}]
dashboards = ["overview", "processes", "sensors", "control", "unknown"]
"""
	level = Path(f'{SWITCH}.level')
	try:
		save_file(page, UNKNOWN, text)
		page.goto(BASE + '/#/tab/unknown')
		lamp = page.get_by_role('switch', name='Lamp', exact=True)
		mode = page.get_by_role('radiogroup', name='Mode', exact=True).get_by_role('radio')
		slider = page.get_by_role('slider', name='Level', exact=True)
		own_lamp = page.get_by_role('switch', name='Own lamp')
		own_mode = page.get_by_role('radiogroup', name='Own mode').get_by_role('radio')
		own_level = page.get_by_role('slider', name='Own level')
		expect(mode).to_have_count(2)
		page.wait_for_timeout(1500)
		expect(lamp).to_be_disabled()
		expect(mode.first).to_be_disabled()
		expect(slider).to_be_disabled()
		# At its least, not filled to a number nobody read.
		check(slider.input_value() == '0', f'the slider with no reading is at {slider.input_value()}')

		def pressed(what, press):
			"""What `press` asks an action for."""
			posts.clear()
			press()
			until(page, lambda: posts, what)
			return posts[0]['params']
		expect(own_lamp).to_be_enabled()
		for n in (1, 2):
			got = pressed(f'the switch without a value pressed, {n}', own_lamp.click)
			check(got.get('to') == 'on', f'the switch without a value asked for {got}')
			expect(own_lamp).to_have_attribute('aria-busy', 'false')
			expect(own_lamp).to_have_attribute('aria-checked', 'false')
		expect(own_mode.last).to_be_enabled()
		got = pressed('a choice without a value picked', own_mode.last.click)
		check(got.get('to') == 'off', f'the choice without a value asked for {got}')
		expect(page.get_by_role('radiogroup', name='Own mode')).to_have_attribute('aria-busy', 'false')
		check(own_mode.evaluate_all('(els) => els.every((e) => e.getAttribute("aria-checked") === "false")'), 'a choice without a value is marked')
		expect(own_level).to_be_enabled()
		check(own_level.input_value() == '0', f'the slider without a value starts at {own_level.input_value()}')
		got = pressed('the slider without a value moved', lambda: own_level.fill('7'))
		check(got.get('level') == 7, f'the slider without a value asked for {got}')
		page.wait_for_timeout(1500)
		check(own_level.input_value() == '7', f'the slider without a value went to {own_level.input_value()}')
		shot(page, '29-unknown', full=False)
		posts.clear()
		level.write_text('{"now": 4}\n')
		SWITCH.write_text('off\n')
		expect(lamp).to_be_enabled()
		expect(lamp).to_have_attribute('aria-checked', 'false')
		expect(mode.last).to_have_attribute('aria-checked', 'true')
		expect(mode.first).to_be_enabled()
		expect(slider).to_be_enabled()
		lamp.click()
		until(page, lambda: posts, 'the switch pressed')
		check(posts[0]['params'].get('to') == 'on', f'the switch asked for {posts[0]}')
		SWITCH.unlink()
		expect(lamp).to_be_disabled()
		expect(mode.first).to_be_disabled()
	finally:
		SWITCH.unlink(missing_ok=True)
		level.unlink(missing_ok=True)
		delete_file(page, UNKNOWN)


# After the other scenarios' files: theirs may give the profile's tabs too, and the last is taken.
FRESH = 'elamond.d/zz-fresh-test.toml'


def test_fresh(T):
	"""A new `ui` that changes nothing on screen (another dashboard, a tab for it) leaves it as it is:
	the focus and what is typed in a table's and a log's search, the row opened; the new tab is there,
	and gone again with its dashboard."""
	page = T.page(allow=[(404, r'^/api/v1/admin/file$')])
	other = page.context.new_page()
	other.goto(BASE + '/#/admin')
	expect(other.get_by_role('heading', name='Overview')).to_be_visible()
	tab = page.get_by_role('tab', name='Fresh', exact=True)
	text = f'[dashboards.fresh]\ntitle = "Fresh"\n\n[[dashboards.fresh.widgets]]\nid = "up"\ntype = "value"\nvalue = "system.uptime"\n\n[profiles.{T.profile}]\ndashboards = ["overview", "processes", "sensors", "control", "fresh"]\n'
	try:
		for where, typed in [('processes', 'elamond'), ('events', 'nothing like it')]:
			page.goto(BASE + f'/#/tab/{where}')
			field = page.get_by_role('main').get_by_role('searchbox')
			expect(field).to_be_visible()
			if where == 'processes':
				row = page.locator('li.t-row', has_text='elamond').first
				# Not by the mouse: the rows move with the readings.
				row.locator('button.t-main, button.t-details').first.dispatch_event('click')
				expect(page.locator('.t-sheet')).to_have_count(1)
			field.click()
			field.press_sequentially(typed)
			field.press('ArrowLeft')
			kept = field.element_handle()
			for there in (True, False):
				with page.expect_response(lambda r: urlsplit(r.url).path == '/api/v1/ui'):
					save_file(other, FRESH, text) if there else delete_file(other, FRESH)
				expect(tab).to_have_count(1 if there else 0)
				check(kept.evaluate('(e) => e.isConnected && document.activeElement === e'), f'{where}: a new ui drew the search anew, or took its focus')
				check(kept.evaluate('(e) => [e.value, e.selectionStart]') == [typed, len(typed) - 1], f'{where}: a new ui changed what was typed')
				if where == 'processes':
					expect(page.locator('.t-sheet')).to_have_count(1)
	finally:
		delete_file(other, FRESH)


def test_grown(T):
	"""A graph added to the dashboard on screen has its points so far, though they came while the new
	`ui` was still on its way."""
	page = T.page(allow=[(404, r'^/api/v1/admin/file$')])
	other = page.context.new_page()
	other.goto(BASE + '/#/admin')
	expect(other.get_by_role('heading', name='Overview')).to_be_visible()
	graph = lambda n, values: f'\n[[dashboards.grown.widgets]]\nid = "g{n}"\ntype = "graph"\nlabel = "Graph {n}"\nvalues = {json.dumps(values)}\n'
	text = f'[profiles.{T.profile}]\ndashboards = ["overview", "processes", "sensors", "control", "grown"]\n\n[dashboards.grown]\ntitle = "Grown"\n' + graph(1, ['cpu.usage'])
	try:
		save_file(other, FRESH, text)
		page.goto(BASE + '/#/tab/grown')
		expect(page.get_by_text('Graph 1', exact=True)).to_be_visible()
		page.wait_for_timeout(6000)
		# The points of the added graph, the only one of two lines: of what keeps them for it.
		page.evaluate("""async () => {
			const { Hist } = await import('/web/js/history.js');
			for (const name of ['replace', 'push']) {
				const own = Hist.prototype[name];
				Hist.prototype[name] = function (...a) {
					if (this.v.length === 2) window.grown = this;
					return own.apply(this, a);
				};
			}
		}""")

		# The new `ui` held back until the lines after it have come.
		def late(route):
			page.wait_for_timeout(2500)
			route.continue_()
		page.route('**/api/v1/ui?*', late)
		save_file(other, FRESH, text + graph(2, ['cpu.usage', 'mem.percent']))
		expect(page.get_by_text('Graph 2', exact=True)).to_be_visible()
		page.unroute('**/api/v1/ui?*')
		until(page, lambda: page.evaluate('() => !!window.grown'), 'the added graph given a point')
		times = page.evaluate('() => [...window.grown.t]')
		check(len(times) >= 6 and times[-1] - times[0] >= 5000, f'the graph added has {len(times)} points, not those so far')
		check(times == sorted(set(times)), f'its points are out of order, or twice: {times}')
	finally:
		delete_file(other, FRESH)


def test_once(T):
	"""A log beside a graph has each line once, whatever comes while a new `ui` is on its way, and
	when that never comes; the graph's points are all there, and a log added has its own lines."""
	page = T.page(allow=[(404, r'^/api/v1/admin/file$'), (503, r'^/api/v1/ui$')])
	other = page.context.new_page()
	other.goto(BASE + '/#/admin')
	expect(other.get_by_role('heading', name='Overview')).to_be_visible()
	log = lambda n: f'\n[[dashboards.once.widgets]]\nid = "l{n}"\ntype = "log"\nscope = "events"\nlabel = "Log {n}"\n'
	graph = lambda n: f'\n[[dashboards.once.widgets]]\nid = "g{n}"\ntype = "graph"\nlabel = "Graph {n}"\nvalues = ["cpu.usage"]\n'
	text = f'[profiles.{T.profile}]\ndashboards = ["overview", "processes", "sensors", "control", "once"]\n\n[dashboards.once]\ntitle = "Once"\n' + log(1) + graph(1)
	lines = lambda n: [t for t in page.get_by_role('log', name=f'Log {n}', exact=True).locator('.log-text').all_inner_texts() if 'Once ' in t]
	said = []

	def say(what):
		elamond('notify', '--level', 'warning', f'Once {what}')
		said.append(what)

	def each_once(n, when):
		until(page, lambda: any(said[-1] in t for t in lines(n)), f'log {n} given "{said[-1]}"')
		page.wait_for_timeout(1500)
		got = [t.split('Once ')[-1].strip() for t in lines(n)]
		check(got == said, f'{when}: log {n} has {got}, not {said}')
	try:
		save_file(other, FRESH, text)
		page.goto(BASE + '/#/tab/once')
		expect(page.get_by_text('Graph 1', exact=True)).to_be_visible()
		say('before')
		each_once(1, 'at first')
		# The points of the graph there from the start, which keeps them through what follows.
		page.evaluate("""async () => {
			const { Hist } = await import('/web/js/history.js');
			const own = Hist.prototype.push;
			Hist.prototype.push = function (...a) { window.kept = this; return own.apply(this, a); };
		}""")

		# The new `ui` never comes: what is drawn goes on.
		held = []
		page.route('**/api/v1/ui?*', lambda route: held.append(route))
		save_file(other, FRESH, text + graph(2))
		until(page, lambda: held, 'the new ui asked for')
		page.wait_for_timeout(1500)
		say('while it fails')
		page.wait_for_timeout(2500)
		for route in held:
			route.fulfill(status=503, body='')
		page.unroute('**/api/v1/ui?*')
		say('after it failed')
		each_once(1, 'the new ui failed')
		times = page.evaluate('() => [...window.kept.t]')
		check(len(times) >= 4 and times == sorted(set(times)), f"the graph's points are out of order, or twice: {times}")
		check(max(b - a for a, b in zip(times[-6:], times[-5:])) < 2500, f'the graph lost points: {times[-6:]}')

		# It comes late, with a log and a graph more.
		held = []
		page.route('**/api/v1/ui?*', lambda route: held.append(route))
		save_file(other, FRESH, text + graph(2) + graph(3) + log(2))
		until(page, lambda: held, 'the new ui asked for')
		page.wait_for_timeout(1500)
		say('on its way')
		page.wait_for_timeout(1500)
		say('still on its way')
		page.wait_for_timeout(1500)
		for route in held:
			route.continue_()
		page.unroute('**/api/v1/ui?*')
		expect(page.get_by_text('Graph 3', exact=True)).to_be_visible()
		say('once there')
		each_once(1, 'the new ui came late')
		each_once(2, 'the new ui came late')
	finally:
		delete_file(other, FRESH)


def test_back(T):
	"""The computer's page left for the admin panel and come back to at once: the lines its log missed
	meanwhile are there, and the level picked for it still is. Lines of another day have their date."""
	page = T.page()
	streams = Streams(page)
	page.goto(BASE + '/#/tab/events')
	log = page.get_by_role('log')
	expect(log).to_be_visible()
	page.get_by_role('radio', name='Warning', exact=True).click()
	elamond('notify', '--level', 'warning', 'Before leaving')
	expect(log.get_by_text('Before leaving')).to_be_visible()
	page.evaluate("location.hash = '#/admin'")
	expect(page.get_by_role('heading', name='Overview')).to_be_visible()
	elamond('notify', '--level', 'warning', 'While away')
	page.wait_for_timeout(2500)
	page.go_back()
	expect(log.get_by_text('Before leaving')).to_have_count(1)
	expect(page.get_by_role('radio', name='Warning', exact=True)).to_have_attribute('aria-checked', 'true')
	elamond('notify', '--level', 'warning', 'Back again')
	expect(log.get_by_text('Back again')).to_be_visible()
	expect(log.get_by_text('While away')).to_have_count(1)
	expect(log.get_by_text('Before leaving')).to_have_count(1)
	check(len(streams.open) == 1, f'{len(streams.open)} streams open')

	# Midnight goes by: with the next line, those there get their date before the time.
	stamp = log.locator('li', has_text='Back again').locator('time')
	expect(stamp).to_have_text(re.compile(r'^\d\d:\d\d:\d\d$'))
	page.clock.set_fixed_time(time.time() + 86_400)
	elamond('notify', '--level', 'warning', 'The next day')
	expect(log.get_by_text('The next day')).to_be_visible()
	expect(stamp).to_have_text(re.compile(r'\S+ \S+ \d\d:\d\d:\d\d$'))
	expect(log.locator('li', has_text='The next day').locator('time')).to_have_text(re.compile(r'\S+ \S+ \d\d:\d\d:\d\d$'))
	shot(page, '30-log-dates', full=False)


def test_cover(T):
	"""Another track of the same player has its own cover, not the one the browser holds for the
	player's address."""
	page = T.page(allow=[(404, r'^/api/v1/media/art$')])
	covers = []

	def cover(route):
		covers.append(route.request.url)
		route.fulfill(content_type='image/svg+xml', headers={'cache-control': 'no-store'}, body=f'<svg xmlns="http://www.w3.org/2000/svg" width="{len(covers) * 10}" height="10"/>')
	page.route('**/api/v1/media/art?*', cover)
	page.goto(BASE + '/#/tab/overview')
	expect(page.get_by_role('meter', name='CPU')).to_be_visible()
	widths = page.evaluate("""async () => {
		const { create } = await import('/web/js/widgets/media.js');
		const env = { live: true, controlOn: true, memory: new Map(), action: () => null, run: async () => {} };
		const media = create({ id: 'm', type: 'media' }, env);
		document.body.append(media.el);
		const widths = [];
		for (const title of ['One', 'Two']) {
			media.update({ players: [{ id: 'p', name: 'Player', status: 'Playing', title, has_art: true }] });
			const img = media.el.querySelector('.media-art img');
			await img.decode();
			widths.push(img.naturalWidth);
		}
		media.destroy?.();
		media.el.remove();
		return widths;
	}""")
	page.unroute('**/api/v1/media/art?*')
	status = page.evaluate("""() => Promise.all(['', '&track=One%00Two'].map(async (more) => (await fetch('/api/v1/media/art?player=none' + more, { headers: { 'Elamon-Client': 'web/test' } })).status))""")
	check(status[0] == status[1], f'the service answers a cover asked with its track otherwise: {status}')
	check(widths == [10, 20], f'the covers of two tracks are {widths} px wide: the second is the first')


def test_drafts(T):
	"""What the editor saves is what it shows: a change made while a save is on its way is kept, and
	saved by the next one; nothing is saved while a field shows what can't be."""
	page = T.page(allow=[(404, r'^/api/v1/admin/file$')], viewport={'width': 1440, 'height': 1000})
	page.goto(BASE + '/#/admin')
	expect(page.get_by_role('heading', name='Overview')).to_be_visible()
	try:
		save_file(page, DRAFTS, '[dashboards.drafts]\ntitle = "Drafts"\n\n[[dashboards.drafts.widgets]]\nid = "load"\ntype = "graph"\nvalues = ["cpu.usage"]\nlabel = "Load"\nrange = 60\n')
		written = lambda: api(page, '/api/v1/admin/editor')['dashboards']
		drafts = lambda: [d['def'] for d in written() if d['id'] == 'drafts'][0]
		page.goto(BASE + '/#/edit/drafts')
		title = page.get_by_role('textbox', name=re.compile(r'^Title'))
		expect(title).to_have_value('Drafts')
		save = page.get_by_role('button', name='Save', exact=True)

		held = []
		page.route('**/api/v1/admin/editor/dashboard', lambda r: held.append(r))
		title.fill('First')
		save.click()
		until(page, lambda: held, 'the save on its way')
		title.fill('Second')
		held[0].continue_()
		page.unroute('**/api/v1/admin/editor/dashboard')
		expect(page.get_by_text(SAVED)).to_be_visible()
		expect(save).to_be_enabled()
		check(drafts()['title'] == 'First', f'the first save wrote {drafts()["title"]}')
		expect(title).to_have_value('Second')
		save.click()
		until(page, lambda: drafts()['title'] == 'Second', 'the change made meanwhile, saved')
		expect(save).to_be_disabled()

		# Typed on while the save is on its way: the forms are drawn anew, the focus and the caret stay
		# (a digit typed next would open a dashboard), in the dashboard's own keys and in a widget's.
		page.get_by_role('listitem', name=re.compile(r'^Load, ')).click()
		for field, caret in [(title, 2), (page.get_by_role('complementary').get_by_role('textbox', name=re.compile(r'^Label')), 1)]:
			held.clear()
			page.route('**/api/v1/admin/editor/dashboard', lambda r: held.append(r))
			field.fill('Typing')
			save.click()
			until(page, lambda: held, 'the save on its way')
			field.focus()
			field.evaluate('(e, at) => e.setSelectionRange(at, at)', caret)
			with page.expect_response(lambda r: urlsplit(r.url).path == '/api/v1/admin/editor'):
				held[0].continue_()
			page.unroute('**/api/v1/admin/editor/dashboard')
			expect(save).to_be_disabled()
			page.wait_for_timeout(300)
			page.keyboard.type('1')
			expect(field).to_have_value('Typing'[:caret] + '1' + 'Typing'[caret:])
			expect(page).to_have_url(re.compile(r'#/edit/drafts$'))
			field.fill('Load')
			with page.expect_response(lambda r: urlsplit(r.url).path == '/api/v1/admin/editor'):
				save.click()
			expect(save).to_be_disabled()

		# A number past its most, typed over one that was right on the way: not saved as that one.
		page.get_by_role('listitem', name=re.compile(r'^Load, ')).click()
		range_ = page.get_by_role('spinbutton', name=re.compile(r'^Range'))
		range_.fill('600')
		expect(save).to_be_enabled()
		range_.fill('600000')
		expect(range_).to_have_attribute('aria-invalid', 'true')
		expect(save).to_be_disabled()
		expect(save).to_have_attribute('title', "A field here holds what can't be saved: put it right first.")
		# What is no number at all: the same, not a key taken out.
		range_.fill('')
		range_.press_sequentially('-')
		expect(range_).to_have_attribute('aria-invalid', 'true')
		expect(save).to_be_disabled()
		# Put right, it saves; a form closed with a wrong one in it keeps the last that was right.
		range_.fill('300')
		save.click()
		until(page, lambda: drafts()['widgets'][0]['range'] == 300, 'the range put right, saved')
		page.get_by_role('listitem', name=re.compile(r'^Load, ')).click()
		range_.fill('120')
		range_.fill('0')
		expect(save).to_be_disabled()
		page.keyboard.press('Escape')
		expect(save).to_be_enabled()

		# Another address with this not saved: asked, and stays until answered.
		page.get_by_role('tab', name='Control').click()
		leave = page.get_by_role('dialog', name='Leave without saving?')
		expect(leave).to_be_visible()
		page.wait_for_timeout(300)
		leave.get_by_role('button', name='Cancel').click()
		expect(leave).to_be_hidden()
		expect(save).to_be_enabled()
	finally:
		editor = api(page, '/api/v1/admin/editor')
		if any(d['id'] == 'drafts' and d.get('editor') for d in editor['dashboards']):
			api(page, '/api/v1/admin/editor/revert', 'POST', {'dashboard': 'drafts', 'base': editor['hash']})
		delete_file(page, DRAFTS)


def test_forget(T):
	"""Forget this browser: back to pairing, and its old cookie is refused."""
	page = T.page(allow=[(401, r'^/api/v1/(ui|stream(/.*)?)$')])
	# The same cookie in another context, let in before.
	old = T.page()
	url = BASE + f'/api/v1/ui?widgets={WIDGETS}'
	client = {'Elamon-Client': 'web/' + T.hello['version']}
	r = old.request.get(url, headers=client)
	check(r.status == 200, f'the cookie got {r.status} before forgetting')
	page.goto(BASE + '/#/')
	expect(page.get_by_role('tablist', name='Dashboards')).to_be_visible()
	page.get_by_role('button', name='More').click()
	page.get_by_role('menuitem', name='Forget this browser').click()
	sure = page.get_by_role('dialog', name='Forget this browser?')
	expect(sure).to_be_visible()
	sure.get_by_role('button', name='Forget this browser').click()
	expect(page.get_by_role('heading', name='Pair this browser')).to_be_visible()
	shot(page, '21-forgotten')
	check(not [c for c in page.context.cookies() if is_cookie(c)], 'the cookie is still there after forgetting')
	# The cookie it had, from the other context: refused, and cleared.
	r = old.request.get(url, headers=client)
	check(r.status == 401 and r.json().get('error') == 'unauthorized', f'the old cookie got {r.status} {r.text()}')
	cleared = [h['value'] for h in r.headers_array if h['name'].lower() == 'set-cookie']
	check(any(v.startswith('__Host-elamon') and 'Max-Age=0' in v for v in cleared), f'the 401 doesn\'t clear the cookie: {cleared}')
	listed = elamond('clients')
	check('web/' not in listed, f'elamond clients still lists a browser: {listed}')


SCENARIOS = [test_pair, test_blocked, test_panels, test_theme, test_layout, test_shell, test_action, test_rows, test_scroll, test_ranges, test_zoom, test_admin, test_files, test_races, test_control, test_editor, test_drawn, test_unknown, test_fresh, test_grown, test_once, test_back, test_cover, test_drafts, test_forget]


def main():
	wanted = set(sys.argv[1:])
	known = {f.__name__.removeprefix('test_') for f in SCENARIOS}
	if wanted - known:
		print(f'no scenario {", ".join(sorted(wanted - known))}; there are {", ".join(f.__name__.removeprefix("test_") for f in SCENARIOS)}', file=sys.stderr)
		return 2
	results = []
	with sync_playwright() as p:
		# Chromium as nixpkgs has it, headless (its own headless shell isn't there).
		browser = p.chromium.launch(channel='chromium')
		T = Run(browser)
		for fn in SCENARIOS:
			name = fn.__name__.removeprefix('test_')
			if wanted and name not in wanted and name != 'pair':
				continue
			t0 = time.monotonic()
			why = None
			try:
				fn(T)
			except Exception as e:
				why = f'{type(e).__name__}: {e}'
				traceback.print_exc()
			problems = T.finish(why is not None, name)
			if problems and why is None:
				why = 'unexpected errors in the page:\n    ' + '\n    '.join(problems)
			elif problems:
				why += '\n  and in the page:\n    ' + '\n    '.join(problems)
			results.append((name, why, time.monotonic() - t0))
			print(f'{"PASS" if why is None else "FAIL"} {name} ({time.monotonic() - t0:.1f} s)', flush=True)
		browser.close()
	print()
	for name, why, secs in results:
		print(f'{"PASS" if why is None else "FAIL"}  {name:8} {secs:5.1f} s' + ('' if why is None else f'\n  {why}'))
	failed = [r for r in results if r[1] is not None]
	print(f'\n{len(results) - len(failed)} passed, {len(failed)} failed; screenshots in {SHOTS}')
	return 1 if failed else 0


if __name__ == '__main__':
	sys.exit(main())
