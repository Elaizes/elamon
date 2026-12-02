# What the VM tests of the service's API share: put before each one's own script (flake.nix), whose
# `APP` (the app a request says it is), `WIDGETS` (the types it draws; none: unsaid) and `AS_ALICE`
# (systemd-run's options to run as the user) these use.
import json

# Every answer of the service, for a test to look through (for a password, say).
seen = []

def call(method, path, auth="", body=None):
	"""The status and the JSON body of a request to the service."""
	data = f"-H 'Content-Type: application/json' -d '{json.dumps(body)}'" if body is not None else ""
	out = machine.succeed(f"curl -sk -X {method} {APP} {auth} {data} -w '\\n%{{http_code}}' 'https://localhost:47823{path}'")
	text, status = out.rsplit("\n", 1)
	seen.append(text)
	return int(status), json.loads(text) if text.strip() else None

def ui(auth):
	status, doc = call("GET", f"/api/v1/ui?widgets={WIDGETS}" if WIDGETS else "/api/v1/ui", auth)
	assert status == 200, (status, doc)
	return doc

def snapshot(auth, dashboard):
	status, snap = call("GET", f"/api/v1/snapshot?dashboard={dashboard}", auth)
	assert status == 200 and snap["dashboard"] == dashboard, (status, snap)
	return snap["widgets"]

def act(auth, id, params, confirm_text=None):
	body = {"params": params}
	if confirm_text is not None:
		body["confirm_text"] = confirm_text
	return call("POST", f"/api/v1/actions/{id}", auth, body)

def pair_code(unit, *args):
	"""Runs `elamond pair --yes` as alice in a unit of its own and returns the code it prints."""
	machine.succeed(f"systemd-run {AS_ALICE} --unit={unit} /run/current-system/sw/bin/timeout 120 /run/current-system/sw/bin/elamond pair --yes {' '.join(args)}")
	pattern = "'^ +[0-9]{3} [0-9]{3} *$'"
	machine.wait_until_succeeds(f"journalctl -u {unit} -o cat | grep -Ec {pattern}", timeout=30)
	return machine.succeed(f"journalctl -u {unit} -o cat | grep -E {pattern} | sed -n 1p | tr -d ' \\n'")

