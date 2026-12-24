#!/usr/bin/env bash
# End-to-end tests of the app on an emulator that adb sees, against a throwaway elamond on 127.0.0.1
# (the emulator reaches it as 10.0.2.2). Installs the debug APK (io.github.elaizes.elamon.debug,
# beside the real app and never in its place), pairs it once, and keeps both sides as they are then:
# the service's settings and data, the app's preferences. Every scenario starts from those, the
# service and the app started anew, so each runs alone and in any order; one that fails doesn't
# stop the rest. What each does is in scenario() below and in the flows it runs (maestro/*.yaml).
#
#   maestro/run.sh                 every scenario but tile-restart, which restarts Android
#   maestro/run.sh look tile       those named alone (pairing comes first whatever is named)
#   maestro/run.sh all tile-restart    everything, as before a release
#
# Builds nothing; first, the debug builds the other tests use too:
#   (cd elamond && cargo build --locked && cargo build --locked --example demo_upsd)
#   ./gradlew :app:assembleDebug
#
#   ELAMOND=path/to/elamond   another build of the service. The builds are looked for in
#   DEMO_UPSD=path            $CARGO_TARGET_DIR (an absolute path) where it is set, else elamond/target.
#   APK=path                  another debug APK (the scenarios reach its data through run-as).
#   OUT=dir                   where the screenshots and logs go; a new temporary folder without it.
#   TMPDIR=dir                where the work folder is made, gone at the end.
#   PORT=47911                the throwaway service's.
#   FONT_SCALE=2.0            a large font; the phone's own comes back after.
#   --yes-real-phone          runs on a phone that isn't an emulator, without the scenarios only an
#                             emulator can do: it wipes the debug app's data there and changes the
#                             font scale while it runs.
# With more than one device attached, ANDROID_SERIAL says which; adb and maestro both use it.
set -euo pipefail
cd "$(dirname "$0")/.."
APP_ID=io.github.elaizes.elamon.debug
target=${CARGO_TARGET_DIR:-elamond/target}
ELAMOND=${ELAMOND:-$target/debug/elamond}
DEMO_UPSD=${DEMO_UPSD:-$target/debug/examples/demo_upsd}
APK=${APK:-app/build/outputs/apk/debug/app-debug.apk}
PORT=${PORT:-47911}
FONT_SCALE=${FONT_SCALE:-1.0}
NAME="Test computer"
fail() { echo "maestro/run.sh: $*" >&2; exit 1; }

# In the order they run. An emulator has no screen lock, so actions ask there instead of unlocking
# the phone; and its home screen, its tiles and its restarts are the tests' to have.
ANYWHERE=(screens stack glance profile ups sources events monitors look ranges own-profile forget)
EMULATOR=(rotate action-away editor widget tile)
RELEASE=(tile-restart)

real_phone=false
named=()
for arg in "$@"; do
	case "$arg" in
		--yes-real-phone) real_phone=true ;;
		all) named+=("${ANYWHERE[@]}" "${EMULATOR[@]}") ;;
		*)
			[[ " pair ${ANYWHERE[*]} ${EMULATOR[*]} ${RELEASE[*]} " == *" $arg "* ]] || {
				echo "maestro/run.sh: no scenario $arg; there are: pair ${ANYWHERE[*]} ${EMULATOR[*]} ${RELEASE[*]}, and all" >&2
				exit 2
			}
			named+=("$arg")
			;;
	esac
done
[[ ${#named[@]} -gt 0 ]] || named=("${ANYWHERE[@]}" "${EMULATOR[@]}")
for f in "$ELAMOND" "$DEMO_UPSD" "$APK"; do
	[[ -f "$f" ]] || { echo "maestro/run.sh: no $f; build it first (see the top of this file)" >&2; exit 2; }
done
ELAMOND=$(realpath "$ELAMOND")

# One device, named, so that adb and maestro talk to the one checked here.
if [[ -z "${ANDROID_SERIAL:-}" ]]; then
	mapfile -t devices < <(adb devices | awk 'NR > 1 && $2 == "device" { print $1 }')
	if [[ ${#devices[@]} -ne 1 ]]; then
		echo "${#devices[@]} devices attached; set ANDROID_SERIAL to the one to use" >&2
		exit 2
	fi
	ANDROID_SERIAL=${devices[0]}
fi
export ANDROID_SERIAL
# Emulators say so in ro.kernel.qemu, newer system images in ro.boot.qemu.
qemu=$(adb shell getprop ro.kernel.qemu | tr -d '\r')
[[ "$qemu" == 1 ]] || qemu=$(adb shell getprop ro.boot.qemu | tr -d '\r')
if [[ "$qemu" != 1 && "$real_phone" != true ]]; then
	echo "$ANDROID_SERIAL is not an emulator; run with --yes-real-phone to use it anyway" >&2
	exit 2
fi

# The font scale and the rotation (rotate.yaml turns the phone), put back as they were afterwards;
# "null" when the phone never had one set: then it is deleted again rather than set.
setting() { adb shell settings get system "$1" | tr -d '\r'; }
put_back() {
	if [[ -z "$2" || "$2" == null ]]; then
		adb shell settings delete system "$1" >/dev/null 2>&1 || true
	else
		adb shell settings put system "$1" "$2" >/dev/null 2>&1 || true
	fi
}
font_scale_before=$(setting font_scale)
rotation_before=$(setting accelerometer_rotation)
user_rotation_before=$(setting user_rotation)
restore_settings() {
	put_back font_scale "$font_scale_before"
	put_back accelerometer_rotation "$rotation_before"
	put_back user_rotation "$user_rotation_before"
}

work=$(mktemp -d)
OUT=${OUT:-$(mktemp -d)}
mkdir -p "$OUT"
OUT=$(realpath "$OUT")
# maestro sends its makers statistics of every run unless told not to, and asks them for a newer
# version; its own temporary files go with the rest.
export MAESTRO_CLI_NO_ANALYTICS=1 MAESTRO_DISABLE_UPDATE_CHECK=true
export MAESTRO_OPTS="${MAESTRO_OPTS:-} -Djava.io.tmpdir=$work"

service=
upsd=
pairing=
# The service writes its history as it stops: waited for, or it writes $work/data again once gone.
stop_service() {
	[[ -n "$service" ]] || return 0
	kill "$service" 2>/dev/null || true
	wait "$service" 2>/dev/null || true
	service=
}
trap 'stop_service; kill $upsd $pairing 2>/dev/null; restore_settings; rm -rf "$work"' EXIT

mkdir -p "$work/cfg/elamond.d" "$work/data"
# A simulated upsd (upst-core's demo, UPS "rack") on a loopback port of its own, for the UPS tab.
"$DEMO_UPSD" > "$work/upsd.addr" 2> "$OUT/upsd.log" &
upsd=$!
for _ in $(seq 20); do
	grep -q ':[0-9][0-9]*$' "$work/upsd.addr" && break
	sleep 0.5
done
upsd_port=$(sed -n 's/^.*:\([0-9][0-9]*\)$/\1/p' "$work/upsd.addr" | head -n 1)
[[ -n "$upsd_port" ]] || { echo "maestro/run.sh: the simulated upsd printed no address" >&2; exit 1; }
# A stand-in Hyprland and ddcutil, first on the service's PATH, and a sysfs and /dev of the test's
# own: the service never sees this computer's real monitors, their backlight or their buses.
# eDP-1 is off, DP-1 the one screen showing a picture, its brightness 60 over DDC on i2c-14.
hypr=$work/hypr
stand_ins() {
	rm -rf "$hypr"
	mkdir -p "$hypr/outputs"
	install -m 755 elamond/src/displays/hyprctl-stand-in.sh "$hypr/hyprctl"
	echo '[{"instance": "test_1", "time": 1, "pid": 1}]' > "$hypr/instances"
	printf 'disabled=true\ndpms=true\nbackend=drm\n' > "$hypr/outputs/eDP-1"
	printf 'disabled=false\ndpms=true\nbackend=drm\n' > "$hypr/outputs/DP-1"
	cat > "$hypr/ddcutil" <<'SH'
#!/bin/sh
here=$(dirname "$0")
case "$3" in
getvcp) printf 'VCP 10 C %s 100\n' "$(cat "$here/vcp")" ;;
setvcp) printf '%s' "$5" > "$here/vcp" ;;
esac
SH
	chmod 755 "$hypr/ddcutil"
	echo 60 > "$hypr/vcp"
}
mkdir -p "$work/sys/class/drm/card1-DP-1" "$work/dev"
ln -s ../../i2c-14 "$work/sys/class/drm/card1-DP-1/ddc"
: > "$work/dev/i2c-14"
# Any password does for the demo; the service reads it from a file, as it does anywhere.
echo "demo" > "$work/nut.password"
chmod 600 "$work/nut.password"
# The test's own settings, a drop-in: the service writes the starter files beside it.
cat > "$work/cfg/elamond.d/test.toml" <<TOML
port = $PORT
listen = "127.0.0.1"
mdns = false
name = "$NAME"
control = true

[actions.hello]
name = "Say hello"
command = ["echo", "hello from the test service"]
confirm = false

[actions.mode]
name = "Mode"
command = ["echo", "mode", "{mode}"]
params.mode = { choices = ["quiet", "fast"], labels = { quiet = "Quiet", fast = "Fast" }, default = "quiet" }

[links.web]
name = "Local web"
url = "http://{host}:$((PORT + 1))"

# A dashboard of the settings' own: a choice for the action above and a reading.
[dashboards.test]
title = "Test"
icon = "rocket"

[[dashboards.test.widgets]]
id = "mode"
type = "select"
action = "mode"
param = "mode"
label = "Mode"
icon = "leaf"
span = 4

[[dashboards.test.widgets]]
id = "load"
type = "value"
value = "cpu.usage"
label = "Test load"
icon = "chip"
spark = true

# The UPS below as a timeline whose legend tells shares too: "On battery · 100% · 14 min".
[[dashboards.test.widgets]]
id = "power"
type = "timeline"
source = "rack"
label = "Rack power"
legend = "both"

# The profile the phone pairs with, and a leaner one elamond clients profile switches it to.
[profiles.phone]
name = "Phone"
theme = "dark"
dashboards = ["overview", "processes", "sensors", "control", "ups", "test", "sources", "events"]

# A UPS on the simulated upsd: its tab, the beeper's switch and the low-battery level it may set.
[sources.rack]
kind = "nut"
ups = "rack"
host = "127.0.0.1"
port = $upsd_port
user = "elamon"
password_file = "$work/nut.password"
commands = ["beeper.*"]
settings = ["battery.charge.low"]

# Sources of the settings' own: a file the scenario "sources" rewrites, a command's JSON, and this
# user's journal, which it writes to.
[sources.counter]
kind = "file"
path = "$work/counter"
format = "text"
interval = 1

[sources.greet]
kind = "command"
command = ["printf", '{"word": "hello", "n": 7}']
interval = 5

[dashboards.sources]
title = "Sources"
icon = "terminal"

[[dashboards.sources.widgets]]
id = "counter"
type = "value"
value = "counter.text"
label = "Counter"
format = "integer"
span = 2

[[dashboards.sources.widgets]]
id = "greet"
type = "status"
value = "greet.word"
label = "Greeting"
span = 2

[[dashboards.sources.widgets]]
id = "journal"
type = "log"
scope = "user"
label = "My journal"
span = 4

# The phone's Quick Settings tile 1: Say hello. Its home-screen widget: four gauges as rings, the
# UPS's status a line under them.
[profiles.phone.android]
tiles = "tiles"
widget = "gauges"

[dashboards.tiles]
title = "Tiles"
widgets = [{ type = "button", action = "hello", label = "Hello" }]

[dashboards.gauges]
title = "Gauges"
widgets = [
  { type = "gauge", value = "cpu.usage", label = "CPU", color = "cpu" },
  { type = "gauge", value = "mem.percent", label = "Memory", color = "memory" },
  { type = "gauge", value = "cpu.temp", label = "Temp", max = 100 },
  { type = "gauge", value = "rack.battery.charge", label = "Rack", color = "battery" },
  { type = "status", value = "rack.status", label = "Rack power" },
]

[profiles.lean]
use = "phone"
name = "Lean"
dashboards = ["overview", "test"]
TOML
# Always started in the background: exec makes $! elamond itself, so the trap can stop it. No
# system bus: power, units and the rest of this computer stay out of the test's reach.
run_elamond() {
	exec env -i PATH="$hypr:$PATH" HOME="$work" ELAMON_CONFIG_DIR="$work/cfg" ELAMON_DATA_DIR="$work/data" \
		ELAMON_SYSFS="$work/sys" ELAMON_DEV="$work/dev" \
		DBUS_SYSTEM_BUS_ADDRESS=unix:path=/nonexistent \
		${ELAMON_PCI_IDS:+ELAMON_PCI_IDS="$ELAMON_PCI_IDS"} \
		"$ELAMOND" "$@"
}
# The service, up once it answers.
start_service() {
	run_elamond serve >> "$OUT/elamond.log" 2>&1 &
	service=$!
	for _ in $(seq 100); do
		kill -0 "$service" 2>/dev/null || break
		if curl -sfk --max-time 2 -o /dev/null "https://127.0.0.1:$PORT/api/v1/hello"; then return 0; fi
		sleep 0.1
	done
	fail "the service didn't start: $(tail -n 5 "$OUT/elamond.log")"
}

# flow NAME [maestro's options]: maestro/NAME.yaml, its screenshots under $OUT.
flow() {
	local name=$1
	shift
	maestro --device "$ANDROID_SERIAL" test --test-output-dir "$OUT" -e NAME="$NAME" "$@" "maestro/$name.yaml"
}
# until_shot NAME: waits until the flow that is running has taken the screenshot NAME: a cue for
# what has to happen with the app's screen as it is there.
until_shot() {
	until [[ -n "$(find "$OUT" -name "$1.png" -newer "$work/seeded")" ]]; do sleep 0.2; done
}
# pair_code LOG: the code `elamond pair` prints there.
pair_code() {
	local code
	for _ in $(seq 100); do
		code=$(grep -a -E '^\s+[0-9]{3} [0-9]{3}\s*$' "$1" | tr -d ' ') && { echo "$code"; return 0; }
		sleep 0.1
	done
	fail "elamond pair printed no code: $(cat "$1")"
}
# How many times the action named ran, by the activity log; hellos: how many times to its end.
runs() { grep -cs "\"what\":\"action $1\"" "$work/data/activity.jsonl" || true; }
hellos() { grep -cs '"what":"action Say hello","result":"ok"' "$work/data/activity.jsonl" || true; }
entries() { (run_elamond clients) | grep -c '^[0-9a-f]\{8\} ' || true; }
# Two keys added to the phone's own table, the last in the file.
own_keys() { printf 'theme = "light"\ndashboards = ["overview", "test"]\n' >> "$phones"; }

# ---- Pairing, and what every scenario starts from --------------------------------------------------

adb uninstall "$APP_ID" > /dev/null 2>&1 || true
adb install -r "$APK" > /dev/null
adb shell settings put system font_scale "$FONT_SCALE"
stand_ins
echo 100 > "$work/counter"
: > "$OUT/elamond.log"
start_service
# The starter and the defaults are written beside the drop-in.
grep -qx 'schema = 3' "$work/cfg/elamond.toml" && [[ -f "$work/cfg/elamond.d/dashboards.toml" && -f "$work/cfg/defaults.toml" && -f "$work/cfg/elamond-schema.json" ]] || fail "elamond.toml, dashboards.toml, defaults.toml or elamond-schema.json wasn't written"
[[ -f "$work/cfg/elamond.d/events.toml" ]] || fail "the service wrote no elamond.d/events.toml with its starter settings"
# --yes: the throwaway service allows the phone without asking at the computer.
run_elamond pair --yes --profile phone > "$work/pair.log" 2>&1 &
pairing=$!
code=$(pair_code "$work/pair.log")
flow pair -e ADDRESS="10.0.2.2:$PORT" -e CODE="$code"
wait "$pairing" || true
pairing=
# The phone has a profile of its own in phones.toml, using the one --profile named.
phones=$work/cfg/elamond.d/phones.toml
grep -qx 'use = "phone"' "$phones" || fail "no profile of the phone's own in $phones"
own=$(sed -n 's/^\[profiles\.\(.*\)\]$/\1/p' "$phones" | tail -n 1)

# Kept as they are now: the app's preferences, in its own data (its key stays in the key store as
# long as the app is installed), and the service's settings and data.
adb shell am force-stop "$APP_ID"
adb shell "run-as $APP_ID sh -c 'rm -rf paired && cp -r shared_prefs paired'"
stop_service
mkdir "$work/paired"
cp -a "$work/cfg" "$work/data" "$work/paired/"
# With CPU's last 40 hours for the long ranges, a point of 50% every 5 minutes, as the service keeps
# them (history/disk.rs): the slot's number and the value, a little-endian u32 and f32.
points=
slot=$(($(date +%s) / 300))
for ((i = slot - 480; i < slot; i++)); do
	printf -v point '\\x%02x\\x%02x\\x%02x\\x%02x\\x00\\x00\\x48\\x42' $((i & 255)) $((i >> 8 & 255)) $((i >> 16 & 255)) $((i >> 24 & 255))
	points+=$point
done
mkdir -p "$work/paired/data/history/5m"
printf '%b' "$points" > "$work/paired/data/history/5m/cpu.usage"

# Both sides as they were right after pairing, whatever the scenario before left: the app stopped,
# without what it read of the computer.
seed() {
	stop_service
	adb shell "am force-stop $APP_ID; cmd statusbar collapse" > /dev/null 2>&1 || true
	put_back accelerometer_rotation "$rotation_before"
	put_back user_rotation "$user_rotation_before"
	adb shell "run-as $APP_ID sh -c 'rm -rf shared_prefs cache/ui cache/widget && cp -r paired shared_prefs'"
	rm -rf "$work/cfg" "$work/data"
	cp -a "$work/paired/cfg" "$work/paired/data" "$work/"
	stand_ins
	echo 100 > "$work/counter"
	touch "$work/seeded"
	start_service
}

# ---- The scenarios ---------------------------------------------------------------------------------

# The first Quick Settings tile is there, and the app has read the computer once but isn't running.
tile=$APP_ID/io.github.elaizes.elamon.tiles.Tile1
add_tile() {
	flow open
	adb shell am force-stop "$APP_ID"
	adb shell cmd statusbar remove-tile "$tile" > /dev/null 2>&1 || true
	adb shell cmd statusbar add-tile "$tile" > /dev/null
}
# tile_says_hello SHOT: the tile clicked as a person does it: with the panel open, where it is bound
# and has read its computer (nothing tells adb when, so the 8 s); what it asks is answered in
# tile.yaml. Say hello runs once.
tile_says_hello() {
	local before
	before=$(hellos)
	adb shell cmd statusbar expand-settings
	sleep 8
	adb shell cmd statusbar click-tile "$tile" > /dev/null
	flow tile -e SHOT="$1"
	adb shell cmd statusbar collapse || true
	for _ in $(seq 60); do [[ $(hellos) -gt $before ]] && break; sleep 1; done
	[[ $(hellos) -eq $((before + 1)) ]] || fail "the tile didn't run Say hello once: $(hellos) after $before"
}

scenario() {
	local code load gauge power mark
	# Not local: the trap runs once the function is over.
	writer=
	answering=
	trap 'kill $writer $answering $pairing 2>/dev/null || true' EXIT
	case $1 in
	# Every tab, a detail page, an action and the settings' own dashboard with an action's choice.
	screens) flow screens ;;
	# The computer's page stays open under Settings (A141); the app, its process killed in the
	# background with Settings on top, comes back on Settings over the computer (A14).
	stack)
		flow stack
		adb shell input keyevent KEYCODE_HOME
		sleep 2
		adb shell am kill "$APP_ID"
		sleep 1
		[[ -z "$(adb shell pidof "$APP_ID" | tr -d '\r')" ]] || fail "am kill left the app running"
		adb shell am start -W -a android.intent.action.MAIN -c android.intent.category.LAUNCHER -n "$APP_ID/io.github.elaizes.elamon.MainActivity" > /dev/null
		flow stack-back
		;;
	# A glance phone sees the basics only. Admin again while the computer's screen stays open: the
	# app notices without being reopened.
	glance)
		(run_elamond clients role all glance)
		flow glance
		(run_elamond clients role all admin)
		flow admin-again
		;;
	# Another profile, and back: the phone's tabs follow with the screen open.
	profile)
		flow open
		(run_elamond clients profile all lean)
		flow profile
		(run_elamond clients profile all phone)
		flow profile-back
		;;
	# The UPS tab of the simulated upsd: the status, the power, a long range, the beeper switched off
	# (the station's own value says so afterwards).
	ups)
		flow ups
		(run_elamond values rack) | grep -E 'ups\.beeper\.status' | grep -i disabled > /dev/null || fail "the beeper wasn't switched off on the simulated upsd: $( (run_elamond values rack) )"
		;;
	# The settings' own sources and the journal, live; a level chip leaves only the warnings. The
	# counter goes up every second meanwhile, each step a line in this user's journal, every fifth
	# a warning, under a name no other run's lines have.
	sources)
		mark=maestro-$(date +%s)
		(
			for ((i = 101; ; i++)); do
				sleep 1
				echo "$i" > "$work/counter"
				if ((i % 5 == 0)); then
					logger -p user.warning -t "$mark" "maestro warning $i"
				else
					logger -t "$mark" "maestro line $i"
				fi
			done
		) &
		writer=$!
		flow sources -e MARK="$mark"
		(run_elamond values greet) | grep 'greet\.word.*hello' > /dev/null || fail "elamond values greet doesn't read the command: $( (run_elamond values greet) )"
		# The flow leaves the tab: the service's journalctl ends with the last stream that showed it.
		for _ in $(seq 20); do pgrep -P "$service" -x journalctl > /dev/null || break; sleep 0.5; done
		! pgrep -P "$service" -x journalctl > /dev/null || fail "the service's journalctl still runs with nobody looking at the journal"
		;;
	# `elamond notify` makes an event before the tab is opened and one while it is open; both are
	# kept, with nowhere to send them (the settings name no target).
	events)
		(run_elamond notify --level warning "maestro event one") || fail "elamond notify failed with the service running"
		(
			until_shot 45-events-one
			run_elamond notify "maestro event two"
		) &
		writer=$!
		flow events
		wait "$writer" || fail "elamond notify failed with the tab open"
		(run_elamond events) | grep 'notify: maestro event two' > /dev/null || fail "elamond events doesn't list what elamond notify made: $( (run_elamond events) )"
		;;
	# What the stand-in Hyprland was told, as Control asked it, and the activity log.
	monitors)
		flow monitors
		grep -qx 'disabled=true' "$hypr/outputs/DP-1" || fail "DP-1 isn't off after its name was typed: $(cat "$hypr/outputs/DP-1")"
		grep -qx 'disabled=false' "$hypr/outputs/eDP-1" || fail "eDP-1 isn't on: $(cat "$hypr/outputs/eDP-1")"
		grep -q "hl.monitor({ output = 'eDP-1', mode = '1920x1080@144.149'" "$hypr/evals" || fail "eDP-1 wasn't turned on with what it had: $(cat "$hypr/evals")"
		grep -q '"what":"display output DP-1 off","result":"ok"' "$work/data/activity.jsonl" || fail "the activity log has no DP-1 off"
		;;
	# What is the phone's own: the app starts on the computer opened last, Back to the list; the scale
	# and the theme set on the phone kept across a restart; the Test tab's timeline tells shares of the time.
	look) flow look ;;
	# The long ranges (0.11.6), named in a drop-in of their own with the computer's screen open; then
	# the drop-in goes with 36 hours shown and zoomed: the graph is back on its own range without a
	# word, the six chips there always were over it.
	ranges)
		flow open
		printf '%s\n' '[history]' 'ranges = ["1h", "12h", "24h", "36h", "48h", "7d", "30d", "1y", "all"]' > "$work/cfg/elamond.d/ranges.toml"
		flow ranges-zoom
		rm "$work/cfg/elamond.d/ranges.toml"
		flow ranges-gone
		;;
	# Two keys added to the phone's own table with the screen open. Then paired again by code: the app
	# proves it is the same phone, so it keeps that table, and the entry before goes.
	own-profile)
		flow open
		own_keys
		flow own-profile
		run_elamond pair --yes > "$work/pair2.log" 2>&1 &
		pairing=$!
		code=$(pair_code "$work/pair2.log")
		flow pair-again -e ADDRESS="10.0.2.2:$PORT" -e CODE="$code"
		wait "$pairing" || true
		grep -q "keeps its profile $own\\|It replaces" "$work/pair2.log" || fail "pairing again didn't replace the entry before: $(cat "$work/pair2.log")"
		[[ $(entries) -eq 1 ]] || fail "more than one entry after pairing again"
		[[ $(grep -c '^\[profiles\.' "$phones") -eq 1 ]] || fail "phones.toml has more than the phone's one table"
		;;
	# Forget computer: the computer unpairs the phone too, and keeps its table, noted, for it to pair
	# again. Paired again by code, without --yes: the person lets it in and gives it that table by
	# name.
	forget)
		own_keys
		flow forget
		(run_elamond clients) | grep '^No phones are paired' > /dev/null || fail "the phone is still paired after Forget computer: $( (run_elamond clients) )"
		if ! { grep -q '^# Unpaired ' "$phones" && grep -qx "\[profiles.$own\]" "$phones"; }; then fail "its table isn't kept with a note: $(cat "$phones")"; fi
		(run_elamond check) | grep "\[profiles.$own\] is no paired phone's" > /dev/null || fail "elamond check doesn't name the table no phone has"
		rm -f "$work/answers"
		mkfifo "$work/answers"
		run_elamond pair < "$work/answers" > "$work/pair3.log" 2>&1 &
		pairing=$!
		exec 3> "$work/answers"
		# As the person at the computer: let the phone in, and give it the table of its name.
		(
			for asked in 'Allow? \[y/N\]' 'Give it to this one? \[y/N\]'; do
				until grep -q "$asked" "$work/pair3.log"; do sleep 0.5; done
				echo y >&3
			done
		) &
		answering=$!
		code=$(pair_code "$work/pair3.log")
		flow pair-again -e ADDRESS="10.0.2.2:$PORT" -e CODE="$code"
		wait "$pairing" || true
		exec 3>&-
		grep -q "had the profile $own" "$work/pair3.log" || fail "pairing wasn't offered the table by name: $(cat "$work/pair3.log")"
		[[ $(entries) -eq 1 ]] || fail "not one entry after pairing again"
		if [[ $(grep -c '^\[profiles\.' "$phones") -ne 1 ]] || grep -q '^# Unpaired ' "$phones"; then fail "the table wasn't taken again: $(cat "$phones")"; fi
		;;
	# A row's sheet, an action's confirmation and its form, and the licences, each turned while open:
	# each action confirmed there runs once.
	rotate)
		flow rotate
		[[ $(runs "Say hello") -eq 1 && $(runs "Mode fast") -eq 1 ]] || fail "not one run of each action confirmed across a rotation: $(cat "$work/data/activity.jsonl")"
		;;
	# What an action says once it has ended (G211): one that fails, one a signal ends, and slow ones the app is sent home
	# during. In a drop-in of their own: Control's actions are as every other scenario sees them.
	action-away)
		cat > "$work/cfg/elamond.d/away.toml" <<'TOML'
[actions.slow]
name = "Slow hello"
command = ["sh", "-c", "sleep 3; echo slow hello from the test service"]
confirm = false

[actions.slower]
name = "Slower hello"
command = ["sh", "-c", "sleep 9; echo slower hello from the test service"]
confirm = false

[actions.fail]
name = "Fail on purpose"
command = ["sh", "-c", "echo failing on purpose; exit 3"]
confirm = false

[actions.killed]
name = "Killed on purpose"
command = ["sh", "-c", "echo as far as it got; kill -KILL $$"]
confirm = false
TOML
		flow action-away
		[[ $(runs "Slow hello") -eq 1 ]] || fail "Slow hello didn't run once with the app sent home: $(cat "$work/data/activity.jsonl")"
		# Whether or not Android cut its connection as the app was away, the action ran on to its end.
		grep -q '"what":"action Slower hello","result":"ok"' "$work/data/activity.jsonl" || fail "Slower hello didn't run to its end with the app's connection cut: $(cat "$work/data/activity.jsonl")"
		;;
	# The dashboard editor (0.11), the computer's to give to the role owner alone: the Test tab edited
	# in the app and saved, found in the editor's file as edited (a gauge between Test load and Rack
	# power), then back to the files; an admin again, no editor in the menu.
	editor)
		local editor_file=$work/cfg/elamond.d/zz-editor.toml
		line_of() { grep -n -x -m 1 "$1" "$editor_file" | cut -d: -f1 || true; }
		(run_elamond clients role all owner)
		flow editor
		[[ -f "$editor_file" ]] || fail "the editor wrote no $editor_file"
		grep -qx '\[dashboards\.test\]' "$editor_file" || fail "the editor's file has no [dashboards.test]: $(cat "$editor_file")"
		load=$(line_of 'id = "load"')
		gauge=$(line_of 'type = "gauge"')
		power=$(line_of 'id = "power"')
		if ! [[ -n "$load" && -n "$gauge" && -n "$power" ]] || ! (( load < gauge && gauge < power )); then fail "the gauge isn't between Test load and Rack power in the editor's file: $(cat "$editor_file")"; fi
		grep -q "\"what\":\"editor: dashboard test (4 widgets)\"" "$work/data/activity.jsonl" || fail "the activity log has no editor: dashboard test (4 widgets)"
		flow editor-revert
		! grep -qx '\[dashboards\.test\]' "$editor_file" || fail "Back to the files left [dashboards.test] in the editor's file: $(cat "$editor_file")"
		grep -q "\"what\":\"editor: dashboard test back to the files\"" "$work/data/activity.jsonl" || fail "the activity log has no editor: dashboard test back to the files"
		(run_elamond clients role all admin)
		flow editor-admin
		;;
	# The home-screen widget, put there by the debug build as a person would drag it (the home screen
	# asks first): the gauges as rings, the status a line under them.
	widget)
		flow open
		adb shell am start -n "$APP_ID/io.github.elaizes.elamon.PinWidgetActivity" > /dev/null
		flow widget
		;;
	# The first Quick Settings tile runs Say hello.
	tile)
		add_tile
		tile_says_hello 60-tile
		adb shell cmd statusbar remove-tile "$tile" > /dev/null || true
		;;
	# The same once the phone has restarted, the app not opened since. Before a release only: Android
	# takes its time.
	tile-restart)
		add_tile
		adb reboot
		adb wait-for-device
		until [[ $(adb shell getprop sys.boot_completed 2>/dev/null | tr -d '\r') == 1 ]]; do sleep 2; done
		sleep 15
		tile_says_hello 61-tile-after-restart
		adb shell cmd statusbar remove-tile "$tile" > /dev/null || true
		;;
	esac
}

times=()
failed=()
for name in "${named[@]}"; do
	[[ "$name" != pair ]] || continue
	if [[ "$real_phone" == true && " ${ANYWHERE[*]} " != *" $name "* ]]; then
		times+=("$name: left out, only for an emulator")
		continue
	fi
	echo "== $name"
	started=$SECONDS
	seed
	# Not in an `if` or beside `||`, where set -e does nothing.
	set +e
	(set -e; scenario "$name")
	status=$?
	set -e
	if [[ $status -eq 0 ]]; then
		times+=("$name: passed in $((SECONDS - started)) s")
	else
		failed+=("$name")
		times+=("$name: FAILED after $((SECONDS - started)) s")
	fi
done
echo "== the whole run: $SECONDS s"
[[ ${#times[@]} -eq 0 ]] || printf '%s\n' "${times[@]}" | tee "$OUT/times.txt"
echo "screenshots and logs: $OUT"
[[ ${#failed[@]} -eq 0 ]] || fail "failed: ${failed[*]}"
