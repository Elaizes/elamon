#!/usr/bin/env bash
# End-to-end run on an emulator that adb sees: builds nothing but the simulated upsd it needs,
# starts a throwaway elamond from
# elamond/target/release on 127.0.0.1 (the emulator reaches it as 10.0.2.2), installs the debug APK
# (io.github.elaizes.elamon.debug, beside the real app and never in its place), pairs, walks every
# screen and the settings' own dashboard with an action's choice, keeps a page open under Settings
# and the computer on screen through the app's process killed in the background, makes the phone a glance one and an
# admin again with elamond clients role, switches its profile and back, opens a long range the
# settings name and zooms a graph and a timeline, makes it an owner to edit
# the settings' own dashboard in the app (and back to the files) and an admin again, changes the phone's own
# profile in elamond.d/phones.toml with its screen open, pairs it again (it keeps that profile), and
# forgets the computer in the app (the computer unpairs it, keeping its table) and pairs once more,
# given that table by name, and leaves the screenshots in $OUT. The test's own settings are a
# drop-in, elamond.d/test.toml, over the
# starter elamond.toml, elamond.d/dashboards.toml and elamond.d/events.toml the service writes at
# its first start (read after them, its name coming after dashboards.toml and events.toml).
#   cargo build --release (in elamond/) and ./gradlew :app:assembleDebug first.
#   ELAMOND=path/to/elamond   another build of the service than elamond/target/release/elamond.
#   FONT_SCALE=2.0 maestro/run.sh   repeats the screens with a large font; the phone's own comes back after.
#   maestro/run.sh --yes-real-phone  runs on a phone that isn't an emulator: it wipes the debug app's
#                                    data there and changes the font scale while it runs.
# With more than one device attached, ANDROID_SERIAL says which; adb and maestro both use it.
set -euo pipefail
cd "$(dirname "$0")/.."
APP_ID=io.github.elaizes.elamon.debug
ELAMOND=$(realpath "${ELAMOND:-elamond/target/release/elamond}")
PORT=${PORT:-47911}
OUT=${OUT:-$(mktemp -d)}
FONT_SCALE=${FONT_SCALE:-1.0}
NAME="Test computer"

real_phone=false
for arg in "$@"; do
	case "$arg" in
		--yes-real-phone) real_phone=true ;;
		*) echo "unknown argument: $arg" >&2; exit 2 ;;
	esac
done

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
# The service writes its history as it stops: waited for, or it writes $work/data again once gone.
trap 'kill "${service:-}" "${pairing:-}" "${upsd:-}" "${writer:-}" "${answering:-}" 2>/dev/null; [[ -z "${service:-}" ]] || wait "$service" 2>/dev/null || true; restore_settings; rm -rf "$work"' EXIT

mkdir -p "$work/cfg/elamond.d" "$work/data"
# A simulated upsd (upst-core's demo, UPS "rack") on a loopback port of its own, for the UPS tab.
DEMO_UPSD=${DEMO_UPSD:-elamond/target/debug/examples/demo_upsd}
[[ -x "$DEMO_UPSD" ]] || (cd elamond && cargo build --example demo_upsd --locked)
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
mkdir -p "$hypr/outputs" "$work/sys/class/drm/card1-DP-1" "$work/dev"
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

# Sources of the settings' own: a file a loop below rewrites, a command's JSON, and this user's
# journal, which the same loop writes to.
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
# What the Sources tab's file holds until a loop below takes it up.
echo 100 > "$work/counter"
run_elamond serve > "$OUT/elamond.log" 2>&1 &
service=$!
sleep 2
fail() { echo "maestro/run.sh: $*" >&2; exit 1; }
# The starter and the defaults are written beside the drop-in.
grep -qx 'schema = 3' "$work/cfg/elamond.toml" && [[ -f "$work/cfg/elamond.d/dashboards.toml" && -f "$work/cfg/defaults.toml" && -f "$work/cfg/elamond-schema.json" ]] || fail "elamond.toml, dashboards.toml, defaults.toml or elamond-schema.json wasn't written"

adb uninstall "$APP_ID" > /dev/null 2>&1 || true
adb install -r "${APK:-app/build/outputs/apk/debug/app-debug.apk}" > /dev/null
adb shell settings put system font_scale "$FONT_SCALE"

# --yes: the throwaway service allows the phone without asking at the computer.
run_elamond pair --yes --profile phone > "$work/pair.log" 2>&1 &
pairing=$!
sleep 3
code=$(grep -a -E '^\s+[0-9]{3} [0-9]{3}\s*$' "$work/pair.log" | tr -d ' ')
flow() { maestro --device "$ANDROID_SERIAL" test --test-output-dir "$OUT" "$@"; }
flow -e ADDRESS="10.0.2.2:$PORT" -e CODE="$code" maestro/pair.yaml
# The phone has a profile of its own in phones.toml, using the one --profile named.
phones=$work/cfg/elamond.d/phones.toml
grep -qx 'use = "phone"' "$phones" || fail "no profile of the phone's own in $phones"
own=$(sed -n 's/^\[profiles\.\(.*\)\]$/\1/p' "$phones" | tail -n 1)
flow -e NAME="$NAME" maestro/screens.yaml
# The computer's page stays open under Settings (A141); the app, its process killed in the background
# with Settings on top, comes back on Settings over the computer (A14).
flow maestro/stack.yaml
adb shell input keyevent KEYCODE_HOME
sleep 2
adb shell am kill "$APP_ID"
sleep 1
[[ -z "$(adb shell pidof "$APP_ID" | tr -d '\r')" ]] || fail "am kill left the app running"
adb shell am start -W -a android.intent.action.MAIN -c android.intent.category.LAUNCHER -n "$APP_ID/io.github.elaizes.elamon.MainActivity" >/dev/null
flow -e NAME="$NAME" maestro/stack-back.yaml
# In a subshell: run_elamond execs. A glance phone sees the basics only.
(run_elamond clients role all glance)
flow -e NAME="$NAME" maestro/glance.yaml
# Admin again while the computer's screen stays open: the app notices without being reopened.
(run_elamond clients role all admin)
flow maestro/admin-again.yaml
# Another profile, and back: the phone's tabs follow with the screen open.
(run_elamond clients profile all lean)
flow maestro/profile.yaml
(run_elamond clients profile all phone)
flow maestro/profile-back.yaml
# The UPS tab of the simulated upsd: the status, the power, a long range, the beeper switched off
# (the station's own value says so afterwards). Here, as the phone has every tab again.
flow -e NAME="$NAME" maestro/ups.yaml
(run_elamond values rack) | grep -E 'ups\.beeper\.status' | grep -i disabled > /dev/null || fail "the beeper wasn't switched off on the simulated upsd: $( (run_elamond values rack) )"
# The settings' own sources and the journal, live; a level chip leaves only the warnings. Meanwhile
# the counter goes up every 2 s from 100, each step a line in this user's journal, every fifth a
# warning.
(
	for i in $(seq 101 400); do
		sleep 2
		echo "$i" > "$work/counter"
		if (( i % 5 == 0 )); then
			logger -p user.warning -t elamon-maestro "maestro warning $i"
		else
			logger -t elamon-maestro "maestro line $i"
		fi
	done
) &
writer=$!
flow maestro/sources.yaml
kill "$writer" 2>/dev/null || true
# Events: `elamond notify` makes one before the tab is opened and one while it is open; both are
# kept, with nowhere to send them (the settings name no target).
(run_elamond notify --level warning "maestro event one") || fail "elamond notify failed with the service running"
( sleep 20; run_elamond notify "maestro event two" ) &
writer=$!
flow maestro/events.yaml
wait "$writer" 2>/dev/null || true
(run_elamond events) | grep 'notify: maestro event two' > /dev/null || fail "elamond events doesn't list what elamond notify made: $( (run_elamond events) )"
[[ -f "$work/cfg/elamond.d/events.toml" ]] || fail "the service wrote no elamond.d/events.toml with its starter settings"
# Monitors: what the stand-in Hyprland was told, as Control asked it, and the activity log.
flow maestro/monitors.yaml
grep -qx 'disabled=true' "$hypr/outputs/DP-1" || fail "DP-1 isn't off after its name was typed: $(cat "$hypr/outputs/DP-1")"
grep -qx 'disabled=false' "$hypr/outputs/eDP-1" || fail "eDP-1 isn't on: $(cat "$hypr/outputs/eDP-1")"
grep -q "hl.monitor({ output = 'eDP-1', mode = '1920x1080@144.149'" "$hypr/evals" || fail "eDP-1 wasn't turned on with what it had: $(cat "$hypr/evals")"
grep -q '"what":"display output DP-1 off","result":"ok"' "$work/data/activity.jsonl" || fail "the activity log has no DP-1 off"
# A row's sheet, an action's confirmation and its form, and the licences, each turned while open:
# each action confirmed there runs once. Not on a real phone, where an action unlocks it instead.
if [[ "$real_phone" != true ]]; then
	runs() { grep -c "\"what\":\"action $1\"" "$work/data/activity.jsonl" || true; }
	hello=$(runs "Say hello")
	fast=$(runs "Mode fast")
	flow maestro/rotate.yaml
	[[ $(runs "Say hello") -eq $((hello + 1)) && $(runs "Mode fast") -eq $((fast + 1)) ]] || fail "not one run of each action confirmed across a rotation: $(cat "$work/data/activity.jsonl")"
	# What an action says once it has ended (G211): one that fails, and a slow one the app is sent
	# home during. In a drop-in of their own, gone after: Control's actions are as every other
	# scenario sees them.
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
TOML
	flow maestro/action-away.yaml
	rm "$work/cfg/elamond.d/away.toml"
	[[ $(runs "Slow hello") -eq 1 ]] || fail "Slow hello didn't run once with the app sent home: $(cat "$work/data/activity.jsonl")"
	# Whether or not Android cut its connection as the app was away, the action ran on to its end.
	grep -q '"what":"action Slower hello","result":"ok"' "$work/data/activity.jsonl" || fail "Slower hello didn't run to its end with the app's connection cut: $(cat "$work/data/activity.jsonl")"
fi
# What is the phone's own: the app starts on the computer opened last, Back to the list; the scale
# and the app's own theme kept across a restart; the Test tab's timeline tells shares of the time.
flow -e NAME="$NAME" maestro/look.yaml
(run_elamond values greet) | grep 'greet\.word.*hello' > /dev/null || fail "elamond values greet doesn't read the command: $( (run_elamond values greet) )"
# The long ranges (0.11.6), named in a drop-in of their own with the computer's screen open: CPU's
# graph offers them, 36 hours is answered, a double tap zooms it and Reset zoom or another chip
# undoes it; the same on the Test tab's timeline. Then the drop-in goes with 36 hours shown and
# zoomed: the graph is back on its own range without a word, the six chips there always were over
# it, as every other scenario sees them.
printf '%s\n' '[history]' 'ranges = ["1h", "12h", "24h", "36h", "48h", "7d", "30d", "1y", "all"]' > "$work/cfg/elamond.d/ranges.toml"
flow maestro/ranges-zoom.yaml
rm "$work/cfg/elamond.d/ranges.toml"
flow maestro/ranges-gone.yaml
# The dashboard editor (0.11), the computer's to give to the role owner alone: the phone made one,
# the Test tab edited in the app and saved, found in the editor's file as edited (a gauge between
# Test load and Rack power), then back to the files; an admin again, no editor in the menu. Not on
# a real phone, where writing the settings unlocks it instead of asking.
if [[ "$real_phone" != true ]]; then
	editor_file=$work/cfg/elamond.d/zz-editor.toml
	line_of() { grep -n -x -m 1 "$1" "$editor_file" | cut -d: -f1 || true; }
	(run_elamond clients role all owner)
	flow -e NAME="$NAME" maestro/editor.yaml
	[[ -f "$editor_file" ]] || fail "the editor wrote no $editor_file"
	grep -qx '\[dashboards\.test\]' "$editor_file" || fail "the editor's file has no [dashboards.test]: $(cat "$editor_file")"
	load=$(line_of 'id = "load"')
	gauge=$(line_of 'type = "gauge"')
	power=$(line_of 'id = "power"')
	if ! [[ -n "$load" && -n "$gauge" && -n "$power" ]] || ! (( load < gauge && gauge < power )); then fail "the gauge isn't between Test load and Rack power in the editor's file: $(cat "$editor_file")"; fi
	grep -q "\"what\":\"editor: dashboard test (4 widgets)\"" "$work/data/activity.jsonl" || fail "the activity log has no editor: dashboard test (4 widgets)"
	flow maestro/editor-revert.yaml
	! grep -qx '\[dashboards\.test\]' "$editor_file" || fail "Back to the files left [dashboards.test] in the editor's file: $(cat "$editor_file")"
	grep -q "\"what\":\"editor: dashboard test back to the files\"" "$work/data/activity.jsonl" || fail "the activity log has no editor: dashboard test back to the files"
	(run_elamond clients role all admin)
	flow maestro/editor-admin.yaml
fi
# The flow leaves the tab: the service's journalctl ends with the last stream that showed it.
for _ in $(seq 20); do pgrep -P "$service" -x journalctl > /dev/null || break; sleep 0.5; done
! pgrep -P "$service" -x journalctl > /dev/null || fail "the service's journalctl still runs with nobody looking at the journal"
# Its own profile again, then two keys added to its table with the screen open: the last table in
# the file is the phone's.
(run_elamond clients profile all "$own")
printf 'theme = "light"\ndashboards = ["overview", "test"]\n' >> "$phones"
flow maestro/own-profile.yaml
# Paired again by code: the app proves it is the same phone, so it keeps that table, and the entry
# before goes.
run_elamond pair --yes > "$work/pair2.log" 2>&1 &
pairing=$!
sleep 3
code=$(grep -a -E '^\s+[0-9]{3} [0-9]{3}\s*$' "$work/pair2.log" | tr -d ' ')
flow -e ADDRESS="10.0.2.2:$PORT" -e CODE="$code" maestro/pair-again.yaml
wait "$pairing" || true
grep -q "keeps its profile $own\\|It replaces" "$work/pair2.log" || fail "pairing again didn't replace the entry before: $(cat "$work/pair2.log")"
[[ $( (run_elamond clients) | grep -c '^[0-9a-f]\{8\} ') -eq 1 ]] || fail "more than one entry after pairing again"
[[ $(grep -c '^\[profiles\.' "$phones") -eq 1 ]] || fail "phones.toml has more than the phone's one table"
# Forget computer: the computer unpairs the phone too, and keeps its table, noted, for it to pair
# again. Paired again by code, without --yes: the person lets it in and gives it that table by name.
flow -e NAME="$NAME" maestro/forget.yaml
(run_elamond clients) | grep '^No phones are paired' > /dev/null || fail "the phone is still paired after Forget computer: $( (run_elamond clients) )"
if ! { grep -q '^# Unpaired ' "$phones" && grep -qx "\[profiles.$own\]" "$phones"; }; then fail "its table isn't kept with a note: $(cat "$phones")"; fi
(run_elamond check) | grep "\[profiles.$own\] is no paired phone's" > /dev/null || fail "elamond check doesn't name the table no phone has"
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
sleep 3
code=$(grep -a -E '^\s+[0-9]{3} [0-9]{3}\s*$' "$work/pair3.log" | tr -d ' ')
flow -e ADDRESS="10.0.2.2:$PORT" -e CODE="$code" maestro/pair-again.yaml
wait "$pairing" || true
kill "$answering" 2>/dev/null || true
exec 3>&-
grep -q "had the profile $own" "$work/pair3.log" || fail "pairing wasn't offered the table by name: $(cat "$work/pair3.log")"
[[ $( (run_elamond clients) | grep -c '^[0-9a-f]\{8\} ') -eq 1 ]] || fail "not one entry after pairing again"
if [[ $(grep -c '^\[profiles\.' "$phones") -ne 1 ]] || grep -q '^# Unpaired ' "$phones"; then fail "the table wasn't taken again: $(cat "$phones")"; fi
# The home-screen widget, put there by the debug build as a person would drag it (the home screen
# asks first): the gauges as rings, the status a line under them. Only on an emulator, whose home
# screen it changes.
if [[ "$real_phone" != true ]]; then
	adb shell am start -n "$APP_ID/io.github.elaizes.elamon.PinWidgetActivity" > /dev/null
	flow -e NAME="$NAME" maestro/widget.yaml
fi
# The first Quick Settings tile runs Say hello, before and after the phone restarts, without the
# app opened in between. Only on an emulator, which restarts here.
if [[ "$real_phone" != true ]]; then
	hellos() { grep -c '"what":"action Say hello","result":"ok"' "$work/data/activity.jsonl" || true; }
	tile=$APP_ID/io.github.elaizes.elamon.tiles.Tile1
	adb shell am force-stop "$APP_ID"
	adb shell cmd statusbar add-tile "$tile" > /dev/null
	# A tile is clicked as a person does it: with the panel open, where it is bound and has read
	# its computer; what it asks is answered in tile.yaml.
	click_tile() {
		adb shell cmd statusbar expand-settings
		sleep 8
		adb shell cmd statusbar click-tile "$tile" > /dev/null
		flow -e SHOT="$1" maestro/tile.yaml
		adb shell cmd statusbar collapse || true
	}
	before=$(hellos)
	click_tile 60-tile
	for _ in $(seq 30); do [[ $(hellos) -gt $before ]] && break; sleep 1; done
	[[ $(hellos) -eq $((before + 1)) ]] || fail "the tile didn't run Say hello once: $(hellos) after $before"
	adb reboot
	adb wait-for-device
	until [[ $(adb shell getprop sys.boot_completed | tr -d '\r') == 1 ]]; do sleep 2; done
	sleep 15
	before=$(hellos)
	click_tile 61-tile-after-restart
	for _ in $(seq 60); do [[ $(hellos) -gt $before ]] && break; sleep 1; done
	[[ $(hellos) -eq $((before + 1)) ]] || fail "the tile didn't run Say hello once after the phone restarted: $(hellos) after $before"
	adb shell cmd statusbar remove-tile "$tile" > /dev/null || true
fi
echo "screenshots: $OUT"
