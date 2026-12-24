# Elamon user guide

Elamon lets you watch and control a Linux computer from an Android phone or a browser. It has two
parts:

- **the app**, on a phone with Android 8 or newer;
- **elamond**, the Elamon service, on the computer. It reads the computer's own counters and shows
  them only to the phones and browsers you paired with it. It runs as your user, without root.

The phone or the browser talks to the computer directly: on the same network, or over a VPN both
are on (Tailscale, WireGuard and the like). Nothing goes through a server.

> **A personal project.** Elamon is made for its author's own use, on NixOS. It isn't tied to one
> computer: every change is also built and tested on Debian, Ubuntu, Fedora, Arch and openSUSE
> Tumbleweed. This guide is all the support there is.

Read [Install](#install) and [Pair](#pair) first; that is enough to watch.
[Your first button](#your-first-button) and [Your own panel](#your-own-panel) come next if you want
more. The rest is there for when you need it.

| Also here | |
|---|---|
| [Settings reference](config.md) | every key of the settings, with its default |
| [UPSes and power stations](ups.md) | a UPS or an EcoFlow station beside the computer |
| [NixOS and Home Manager](nixos.md) | the modules and their options |

**Six words** this guide uses:

| Word | Is |
|---|---|
| dashboard | a page of widgets, described in the computer's settings |
| widget | one thing on it: a gauge, a graph, a table, a button |
| tab | a dashboard at the bottom of the app (or at the side of the web page) |
| profile | which tabs a phone has and how the app starts out looking |
| role | what a phone may see and do |
| drop-in | a settings file of your own, in `~/.config/elamon/elamond.d/` |

## Install

### The service

**On NixOS** or with Home Manager, use the module: [NixOS and Home Manager](nixos.md). Then go on
with [the app](#the-app).

**On any other distribution with systemd**, run this on the computer, as yourself, not as root:

```sh
curl -fsSL https://raw.githubusercontent.com/Elaizes/elamon/main/install.sh | sh
```

It puts the newest release's `elamond` in `~/.local/bin` after checking its SHA-256, and runs
`elamond setup`, which writes the settings to start from and starts the service for your user. It
needs an `x86_64` or `aarch64` computer with glibc 2.28 or newer (Debian 10, Ubuntu 20.04, RHEL 8
and later). For anything else, [build it from source](development.md#build-from-source).

At the end, setup prints up to three things to do **as root**. Copy them from the terminal:

| Command | What it's for |
|---|---|
| `sudo loginctl enable-linger YOUR_USER` | keeps the service running while you're logged out |
| the firewall's commands | let the phone reach the service ([ports](#when-the-phone-doesnt-find-the-computer)) |
| `sudo install -m 0644 … /etc/polkit-1/rules.d/50-elamond.rules` | lets phones restart, sleep and shut down, once you [allow control](#power-and-system-units) |

Then check it:

```sh
elamond setup --check
```

`OK` works, `!` needs something (the line says what), `?` can't be told without root, `-` isn't on
this computer and isn't needed.

- *elamond: command not found*: `~/.local/bin` isn't on your `PATH`. Call it as
  `~/.local/bin/elamond`, or log in again.
- To read the script before it runs, download `install.sh`, read it, then `sh install.sh`. Options:
  `--version X.Y.Z` for another release, `--no-setup` to only put the binary in place, `--force` over
  one that is there. Piped, they go after `sh -s --`.
- `elamond setup` may be run again at any time: it changes only what changed. `--print` shows what it
  would do.
- Without systemd, have your init system run `elamond serve` as your user at login.

### The app

On the phone, open [the latest release](https://github.com/Elaizes/elamon/releases/latest),
download the `.apk` file under *Assets* and open it. Android asks once to allow installing apps from
your browser. The app isn't in any store.

If the latest release has no `.apk`, it changed only the service: take the one from the newest
[release](https://github.com/Elaizes/elamon/releases) that has it.

You should see *Watch a computer* on an empty home screen. Next, pair it.

## Pair

<img src="images/phone-pair.png" width="24%" align="right" alt="The app: pairing, the certificate's digits to compare with what elamond pair shows">

1. On the computer, run:

   ```sh
   elamond pair
   ```

   It prints a QR code, a six-digit code and a `Certificate:` line, and waits.

2. On the phone, point the **camera** at the QR code and open the link. The app opens; tap *Pair*.

   Without the camera: in the app, tap the computer under *Found on this network*, or *Add
   computer* and type its address. The app shows the certificate's digits. Check that they match the
   `Certificate:` line, then enter the code.

3. Back on the computer, `elamond pair` asks:

   ```
     Phone "Pixel 9" from 192.0.2.23 asks to pair as admin. Allow? [y/N]
   ```

   Type `y`. The phone opens the computer.

The code works for five minutes, for one phone. Any answer but `y`, or none within 90 seconds, turns
the phone away; run `elamond pair` again for another try.

The phone is now `admin`: it may do everything a phone can, once you allow control. For someone
else's phone, use `elamond pair --role glance` ([roles](#other-phones-and-roles)).

### When the phone doesn't find the computer

The service needs two ports open on the computer:

| Port | For |
|---|---|
| TCP 47823 | the app and the web page |
| UDP 5353 | the app finding the computer by itself, on the local network only |

`elamond setup` prints the commands for your firewall. By hand:

| Firewall | Commands |
|---|---|
| NixOS | `services.elamond.openFirewall = true;` |
| firewalld (Fedora, openSUSE) | `sudo firewall-cmd --permanent --add-port=47823/tcp`<br>`sudo firewall-cmd --permanent --add-service=mdns`<br>`sudo firewall-cmd --reload` |
| ufw (Ubuntu, when it's on) | `sudo ufw allow 47823/tcp`<br>`sudo ufw allow 5353/udp` |
| nftables | `sudo nft insert rule inet filter input tcp dport 47823 accept`<br>`sudo nft insert rule inet filter input udp dport 5353 accept`<br>and the same in `/etc/nftables.conf`, or they're gone after a reboot |

Many guest Wi-Fi networks, and every VPN, block the finding. *Add computer* with an address
`elamond pair` prints still works there.

### Away from home

Put the computer and the phone on one VPN, such as Tailscale. A paired phone learns the computer's
VPN address and Tailscale name by itself, and tries all the addresses it knows whenever its network
changes. There's nothing to pair again.

If the computer has another name that always leads to it, give it in `names`
([reference](config.md#names-in-the-pairing-link)). To let the service listen on the VPN alone, set
`listen` ([reference](config.md#where-the-service-listens)).

## Look around

### Home

Each paired computer is a card with its first three figures and its state:

| State | Meaning |
|---|---|
| *Online* | it answers |
| *Offline* | it's off, asleep, on another network, or the service stopped |
| *Not paired* | the computer no longer accepts this phone |
| *Needs updating* | the app and the service are from versions that don't work together |

The app opens on the computer you opened last. Back goes to the list.

### A computer

The tabs at the bottom are the computer's dashboards. The standard ones:

- **Overview**: tiles for the CPU, memory, each graphics card, temperature, network, storage and
  battery. Tap a tile for its page, with graphs, details and the processes that use the most.
- **Processes**: sort with the chips, search by name, command, user or PID, tap one for its details.
- **Sensors**: every temperature and fan. A row's bar fills toward that sensor's critical limit.
- **Control**: what the phone may do to the computer ([Your first button](#your-first-button)).
- **A UPS or a power station** has a tab of its own once it is in the settings
  ([UPSes](ups.md)).

A graphics card that switched itself off shows as *Asleep*: the service doesn't wake it to read it.

**Graphs.** Drag a finger across one to read a moment. Larger ones have chips for longer ranges, from
1 hour to everything kept on disk. Pinch to zoom, double-tap to zoom in twice; *Reset zoom* goes
back. Which ranges there are, and how long points are kept:
[the long history](config.md#the-long-history).

**The journal** is behind a button on Control: the system's log, warnings first. The chips pick the
least level shown; the search looks through all of the journal, not only the lines on screen;
*Load older* goes back. Tap a line to read all of it, hold it to copy it. If it says *Only this
user's journal*, your user may not read the system's. Add it to the group, then restart the
computer:

```sh
sudo usermod -aG systemd-journal YOUR_USER
```

### Settings

Settings, behind the gear on the home screen and in a computer's ⋮ menu, has two kinds of rows.

**This phone's own**, how the app looks and feels here: *Theme*, *Pure black*, *Wallpaper colours*
(Android 12 and newer), *Animations*, *Blur*, *Haptics*, *Keep the screen on* and *Scale*.

- Until you change a row, it shows what the computer's profile says.
- Once you change it, your choice holds for every computer.
- *Use the computer's settings* takes back all your choices but the scale.
- *Keep the screen on* works while a computer is on screen and connected.

**What the computer decides**, to read only: how often readings come, the units, whether the app asks
before an action, and what it unlocks the phone for. They are in the phone's
[profile](config.md#profiles), in the computer's settings. *Tabs, widget and tiles* below them opens
the editor, on a phone with the `owner` role.

### Outside the app

The app can show the computer in three more places. Each shows a dashboard you name in the phone's
profile; none is set at first.

| Place | Shows | Key |
|---|---|---|
| the home-screen widget | gauges as small rings, other readings as lines | `widget` |
| four Quick Settings tiles | the dashboard's first four buttons and switches | `tiles` |
| the computer's card in the app | figures, small graphs, quick actions | `card` |

With the `owner` role, pick the dashboards on the phone: ⋮ → *Tabs, widget and tiles*. By hand, put
this in a drop-in ([how](#by-hand)):

```toml
[dashboards.phone]
title = "On the phone"
widgets = [
  { type = "gauge", value = "cpu.usage", label = "CPU" },
  { type = "value", value = "cpu.temp", label = "Temperature" },
]

[dashboards.tiles]
title = "Tiles"
widgets = [
  { type = "button", action = "power.lock", label = "Lock", icon = "lock" },
  { type = "button", action = "power.suspend", label = "Sleep", icon = "moon" },
]

[profiles.default.android]
widget = "phone"
tiles = "tiles"
```

Then add the widget from the phone's home screen, and the tiles (*Elamon tile 1* to *4*) from the
edit view of Quick Settings.

- The widget reads the computer every 30 minutes (`widget_minutes`, 15 at the least), and when
  you tap it. It says when it last read.
- A tile asks before it acts, as the app does, and has you unlock a locked phone.
- With several computers paired, the widget asks which one when you add it, and the app's Settings
  picks the one for the tiles.

### Forget a computer

⋮ → *Forget computer* removes it from the phone and unpairs the phone on the computer. If the
computer can't be reached, the app says so: run `elamond revoke ID` there.

## Your first button

<img src="images/phone-control.png" width="24%" align="right" alt="The app: Control, with the power profile, the computer's own actions and its power buttons">

A button on the phone runs a command on the computer. You write the command here; the phone can only
press it.

**1. Allow control.** Run `elamond edit`, find `control = false` near the top and change it to
`control = true`. Save and close. (On NixOS, set `services.elamond.settings.control = true;` and
rebuild.)

**2. Write the button.** Run `elamond edit ~/.config/elamon/elamond.d/mine.toml` and add:

```toml
[actions.backup]
name = "Back up"
command = ["/home/me/bin/backup.sh"]
```

Use the full path of a program you have. `command -v NAME` prints it.

**3. Check it.** `elamond check` should begin with *The settings are sound*. If not, it names the file
and the line.

**4. Press it.** On the phone, open **Control**. *Back up* is under *Actions*. The app asks first, or
has you unlock the phone, then says how it ended. If the command failed, what it printed opens by
itself.

No button? See [When something doesn't work](#when-something-doesnt-work).

Good to know:

- `elamond edit` opens `$EDITOR`, or `vi`. A file with a mistake never replaces the good one.
- The service takes a change up within seconds. No restart is needed.
- The command runs without a shell, as your user. For a pipe or a `$VARIABLE`, write a script and
  name the script.
- It is stopped after 60 seconds unless you give a longer `timeout`. It runs on to its end even if you
  leave the app.

A command can take a choice, a number or a yes/no from the phone, but only from the values you allow:

```toml more
[actions.brightness]
name = "Screen brightness"
command = ["brightnessctl", "set", "{level}"]
params.level = { choices = ["10%", "50%", "100%"], default = "50%" }
```

All the keys: [Actions](config.md#actions).

### What else is on Control

| Section | Does | Needs |
|---|---|---|
| Links | opens web pages the computer hosts; starts, stops and restarts their services | [links](config.md#links) in the settings |
| Media | play, pause, skip, seek; the volume | a player with MPRIS; `wpctl` or `pactl` for the volume |
| Power profile | switches it | power-profiles-daemon |
| Actions | your own buttons | the step above |
| Power | *Lock*, *Sleep*, *Restart*, *Shut down* | the polkit rule, all but *Lock* |
| Displays | the monitors and their modes | |
| Monitors | each one on or off, its picture and brightness | Hyprland with Lua settings ([monitors](config.md#monitors)) |
| Journal, Events, Activity log | what happened on the computer | the `monitor` role |

What the computer can't do is left out. Quit and force-kill are on the Processes tab, in a process's
details.

A link is a few lines in a drop-in. `{host}` is the address the phone reached the computer at, so it
works at home and over a VPN:

```toml more
[links.media]
name = "Media server"
url = "http://{host}:8096"
unit = "jellyfin.service"
scope = "system"
```

Tap the row to open the page. Hold it for *Start*, *Stop*, *Restart* and the unit's *Journal*. Leave
`unit` and `scope` out for a link that only opens.

### Power and system units

Restarting, sleeping, shutting down, switching the power profile and starting **system** units all
need polkit's permission, which the service can't ask you for. Without it the phone says *The computer
didn't allow that*.

`elamond setup` writes a rule for it and prints the `sudo install …` line that puts it in place. After
you add a link with `scope = "system"`, run `elamond setup` again and install the new rule: it names
the units.

- On NixOS the module writes the rule: [polkit](nixos.md#polkit).
- On Ubuntu 22.04 the rule has no effect: its polkit (0.105) doesn't read such files. 24.04 and
  newer do.
- *Lock* needs no rule, but your desktop has to react to logind's lock signal. GNOME and KDE do. On a
  bare compositor, set it up, for example with hypridle's `lock_cmd`.

## Your own panel

A panel is a dashboard of your own: a tab you fill with gauges, graphs and buttons.

### The easy way: the editor

The editor needs the `owner` role, because whoever may change the settings can run anything on the
computer. Give it only to a phone or browser of your own:

```sh
elamond clients                  # find the ID
elamond clients role ID owner
```

- **On the phone**: ⋮ → *New dashboard*. Touch and hold a widget's handle to move it, tap a widget for
  its settings.
- **In [the browser](#in-a-browser)**: ⋮ → *New dashboard*. Drag widgets, or change them in the form
  beside.

<img src="images/web-editor.png" width="70%" alt="The web page: the dashboard editor on the Overview, its keys and the widgets as they read now">

Name it, leave the box that adds it to your tabs ticked, add widgets, and save. *Edit dashboard* on
the phone, or *Edit* in the browser, changes any dashboard later, the standard ones too.

- A button can run any action the settings have. The editor can't write the action itself: that is
  [the step before](#your-first-button).
- What you save goes to a file of its own, `elamond.d/zz-editor.toml`, and goes over the other files.
  From then on, changing the same dashboard in another file shows nothing, until *Back to the files*
  takes the editor's copy out.
- If someone else saved first, nothing is lost: the editor says so, and you choose whose to keep.

### By hand

Add this to `mine.toml`, below [the button](#your-first-button):

```toml more
[dashboards.mine]
title = "Mine"
icon = "gauge"
widgets = [
  { type = "gauge", value = "cpu.usage", label = "CPU" },
  { type = "gauge", value = "mem.percent", label = "Memory" },
  { type = "button", action = "backup", label = "Back up" },
]

[profiles.default]
dashboards = ["overview", "ups", "processes", "sensors", "control", "mine"]
```

The last line is the list of tabs, in order. It replaces the old list, so keep the tabs you still
want.

Run `elamond check`. The open app gets the new tab by itself.

- `elamond values` lists everything a widget can show on this computer.
- `elamond defaults dashboards.overview` prints a standard dashboard, to copy from.
- `[profiles.default]` is what every phone starts from. For one phone only, put `dashboards` in its own
  table in `elamond.d/phones.toml`. For another dashboard on one phone, make a second one and name it
  there.
- Drop-ins are read by name, and a later one wins. One that changes a standard dashboard or rule has
  to sort after `events.toml`; `mine.toml` does.

Every widget and its keys: [Widgets](config.md#widgets).

### A number of your own

A widget can also show what a program prints, what a web service answers or what a file holds. That
is a **source**. This one asks `date` for the week of the year, once an hour:

```toml more
[sources.week]
kind = "command"
command = ["date", "+%V"]
format = "text"
interval = 3600
```

`elamond values week` reads it now and shows the name to use, `week.text`. Then add a line to the
panel's `widgets`:

```toml fragment
  { type = "value", value = "week.text", label = "Week", format = "integer" },
```

A web service with JSON works the same way: `kind = "http"`, its `url`, and each value in the answer
gets a name (`app.queue.length`). Tokens, errors and how often a source is read:
[Sources](config.md#commands-web-services-and-files-command-http-file).

A dashboard on which every widget has a `when` appears only once its source has read well. If the
first read failed, it can stay away until the service restarts. Keep one widget without a `when` in
it.

## Other phones and roles

Each phone and browser has a role. Each role allows what the one before it does, and more:

| Role | Sees | Does, with control on |
|---|---|---|
| `glance` | load, memory, temperatures, disks, network, battery, UPSes | nothing |
| `monitor` | everything: processes, monitors, links, the journal, the events | nothing |
| `operate` | everything | links' units, media, the power profile, monitors, your actions |
| `admin` | everything | also power, ending processes, a power station's outlets |
| `owner` | everything | also the settings: the editor and the admin panel |

```sh
elamond pair --role glance        # give a role as you pair
elamond clients                   # who is paired, with IDs
elamond clients role ID monitor   # change it later; applies at once
elamond revoke ID                 # unpair one
```

`elamond pair` gives `admin` unless you name another role, or set `default_role` in the settings. A
phone gets nothing its role may not see, whatever its tabs are.

**Fewer tabs for a guest.** Make a profile and pair with it:

```toml more
[profiles.guest]
use = "default"
dashboards = ["overview", "sensors"]
```

```sh
elamond pair --profile guest --role glance
```

The role keeps a guest from acting; the profile only decides what the app looks like. Each phone also
has a small table of its own in `elamond.d/phones.toml`: [Phones](config.md#phones).

**Stop every phone at once.** `elamond control off` on the computer: phones still see, but none can
act, until `elamond control on`. It survives a restart.

**A lost phone.** `elamond clients`, then `elamond revoke ID --with-added`. Its key stops working at
once, on open connections too.

**Who did what.** Control → *Activity log* lists everything phones asked for, done or refused. It is in
`~/.local/share/elamon/activity.jsonl` too.

## Notifications

The service can tell you when a disk fills up, a unit fails, or a UPS goes to battery, with the app
closed. It sends the notification to an [ntfy](https://ntfy.sh) topic, and the ntfy app on the phone
shows it.

1. Install the **ntfy** app on the phone. In Android's battery settings, let it run unrestricted, or
   notifications come late.
2. Make up a long random topic and subscribe to it in the ntfy app. On the public server, whoever
   knows the topic can read it. `openssl rand -hex 16` makes a good one.
3. On the computer, put the topic in a file only you can read:

   ```sh
   (umask 077; echo 'the-topic-you-made-up' > ~/.config/elamon/ntfy.topic)
   ```

4. Name that file in a drop-in, with your own user name in the path:

   ```toml more
   [notify.phone]
   topic_file = "/home/me/.config/elamon/ntfy.topic"
   ```

5. Try it:

   ```sh
   elamond notify --level warning "Hello from the computer"
   elamond events
   ```

   The second command says how sending it went.

Notifications leave out the names of units, disks and the computer (*A disk is 93% full*), because
the ntfy server can read them. `names = true` in the target sends them. The names are always in the
app: Control → *Events*.

### What you are told of

These rules are on from the start: a filesystem above 90%, the CPU at its critical temperature, a
[link](config.md#links)'s unit that failed, the laptop's battery below 15%, and for a UPS: on
battery, battery low, server not answering. A rule tells once when the trouble starts and once when it
ends. Three more are off: a hot GPU, the power-saver profile, and the computer starting.

Change one by setting its key again in `mine.toml`:

```toml more
[rules.disk]
above = 85

[rules.boot]
enabled = true
```

`boot` is of level `info`, and a target sends from `warning` up: to get it on the phone, add
`level = "info"` to `[notify.phone]`.

A rule of your own watches any value `elamond values` lists:

```toml more
[rules.memory]
value = "mem.percent"
above = 95
for = 120
text = "Memory on {computer} is {value} full"
plain = "Memory is {value} full"
```

For anything a rule can't say, call `elamond notify` from a script:

```sh
/home/me/bin/backup.sh || elamond notify --level critical --title Backup "The backup failed"
```

Its text goes out as written, names and all. Every key, and all the standard rules:
[Events and notifications](config.md#events-and-notifications).

## In a browser

The service has a web page of its own, with the same dashboards and actions as the app.

1. On the computer, run `elamond pair`. Use `elamond pair --role owner` if you want the admin panel in
   this browser.
2. Open the address on its `In a browser:` line, such as `https://192.0.2.10:47823/`.
3. **The browser warns** that the connection isn't private. That is expected: the certificate is the
   computer's own, and no authority signed it. Open the certificate's details and compare its SHA-256
   with the `Certificate:` line in the terminal. If they match, go on. If not, stop.
4. Type the code and answer `y` on the computer, as for a phone.

For a phone's browser, `elamond pair --web` shows a QR code of the page with the code filled in.

- Keep to one address. To a browser, the same computer under another address is another site, and has
  to be paired again.
- A browser stays paired for 30 days after you last opened the page.
- *Theme* and *Layout* are that browser's own. ⋮ → *Forget this browser* unpairs it.
- Keys: `1` to `9` open the tabs, `Esc` closes a dialog or leaves the editor.
- Drag across a graph with the mouse to zoom, double-click to zoom in twice.
- To open the page without the warning, give the service a certificate for a name of yours:
  [a real certificate](config.md#a-real-certificate).

### The admin panel

With the `owner` role, the side bar has more:

| Section | For |
|---|---|
| Overview | the service's state, what `elamond setup --check` says |
| Settings | the merged settings, and the file and line each part comes from |
| Clients | paired phones and browsers: change a role or a profile, revoke |
| Pairing | make a code and let the phone in without a terminal |
| Control | hold control off for everyone (only `elamond control on` lets go) |
| Files | edit the settings files; checked as you type, backed up before each save |
| Activity, Events, Sources | what phones did, what the rules told, what sources read |

A settings file is saved from here only while the settings say `control = true`. Files from Nix can be
read, not saved. To turn the panel, the editor or the whole page off:
[the web page](config.md#the-web-page-and-the-admin-api).

## Update, back up, move, remove

**Update the service and the app together.** Pairings and settings stay.

| Installed with | Update with |
|---|---|
| `install.sh`, or a release by hand | `elamond update` |
| NixOS or Home Manager | `nix flake update elamon`, then rebuild |
| a Nix profile | `nix profile upgrade --all`, then `systemctl --user daemon-reload` and `systemctl --user restart elamond` |
| source | `git pull`, build, install the binary again, then `elamond setup` |

The app: install the new release's `.apk` over the old one.

`elamond update` shows the new release and asks before it installs. It restarts the service on it.
Your settings are never rewritten: `elamond defaults --diff` shows what a new version starts with that
yours don't have.

**Back up before you update.** An older elamond may not read what a newer one wrote. The way back is
the older version with a backup made before the update.

```sh
elamond backup ~/elamond.backup
```

The file holds the computer's identity, the paired phones and the settings, so that phones needn't
pair again. It isn't encrypted: keep it where only you can read it. It leaves out the long history
(copy `~/.local/share/elamon/history/`), and secrets kept in files of their own.

**Move or reinstall.** Install the service on the new system, then:

```sh
systemctl --user stop elamond
elamond restore ~/elamond.backup
systemctl --user start elamond
```

Phones connect as before if they can find the computer: give it the old address, or keep a name they
know, such as its Tailscale name. `--with-settings` puts the settings back too. If phones were
unpaired since the backup, restore lists them and stops; `--with-old-phones` lets them back in.

**A new phone.** Pair it like the first one. Forget the computers on the old phone, or revoke it on
each computer.

**Remove the service.**

1. `systemctl --user disable --now elamond`
2. Delete `~/.local/bin/elamond` and `~/.config/systemd/user/elamond.service`.
3. Delete `~/.config/elamon` and `~/.local/share/elamon`.
4. As root, delete `/etc/polkit-1/rules.d/50-elamond.rules` and close the ports you opened.

## When something doesn't work

Start with `elamond setup --check` and `elamond check`: most lines marked `!` say what to do. The
service's own words are in `journalctl --user -u elamond -e`.

| What happens | What to do |
|---|---|
| The computer isn't under *Found on this network* | Open UDP 5353, or use *Add computer* with an address `elamond pair` prints ([ports](#when-the-phone-doesnt-find-the-computer)). |
| The app can't connect | Is the service running (`systemctl --user status elamond`)? Is TCP 47823 open? Is the phone on the same network or VPN? |
| The service doesn't start again after you fixed its settings (*Start request repeated too quickly*) | systemd gives up for five minutes after ten failures: `systemctl --user reset-failed elamond && systemctl --user restart elamond`. `elamond setup` does it too. |
| It works only while you're logged in | `sudo loginctl enable-linger YOUR_USER` |
| Every phone is cut off after you changed `port` | Phones keep the port they were paired with. Set the old one back, or pair each phone again. |
| *The computer's certificate changed* | After `elamond rotate-cert`: pair again. If you didn't run it, check the network first. |
| *Can't reach* the computer after the service's data was deleted | To the phone it is another computer now. Restore a backup, or pair it as a new one and forget the old one. |
| *Control is off* | Set `control = true`. If it is set, `elamond control status` says why: `elamond control off`, or a mistake in the settings. |
| My button isn't there | `elamond check` names a mistake. Then: is control on, and is the phone's role `operate` or above (`elamond clients`)? |
| My tab isn't there | Its id has to be in the `dashboards` of the profile that phone uses. If the phone's tabs were changed in the editor, the editor's list wins: change it there. |
| *This phone's role on the computer doesn't allow that* | `elamond clients role ID ROLE` ([roles](#other-phones-and-roles)) |
| *The computer didn't allow that* | Install the polkit rule `elamond setup` prints. On Ubuntu 22.04 it has no effect ([power](#power-and-system-units)). |
| A command works in the terminal, not from the phone | The service's `PATH` is shorter: give the program's full path. Pipes and `~` need a script. |
| *Lock* does nothing | The desktop doesn't react to logind's lock signal ([power](#power-and-system-units)). |
| A link opens but the page doesn't load | It may listen on 127.0.0.1 only. Make it listen on the network. |
| No *Edit* or admin panel | The role has to be `owner`: `elamond clients role ID owner`. |
| *Writing the settings from here is off*, or control is held off | The message says which: `[web] write = false`, `elamond control off`, or `control = false`. Change it at the computer. |
| *The file changed on disk since it was read here* | Something else wrote it meanwhile. Your text is still there: look at the disk version, then choose. |
| The browser asks to pair again | 30 days passed, or it is another address than the one you paired at. |
| My source shows `—` or nothing | `elamond values ID` says what it reads, or why it can't. |
| No notification comes | `elamond events` says how each was sent. `sent`: look at the ntfy app's topic and battery settings. `not sent: below warning`: the target's `level`. |
| No temperatures or fans | `sudo sensors-detect` (lm-sensors), then restart the service. |
| A graphics card shows no load | Intel doesn't report it; the app shows the clock. NVIDIA needs its own driver. |
| No *Monitors*, or no brightness slider | `elamond check` says what is missing ([monitors](config.md#monitors)). |
| The UPS says *Unreachable* or *No data* | [When the station doesn't answer](ups.md#when-the-station-doesnt-answer) |

## Security

- **Who gets in.** A phone or browser is paired only when you say `y` at the computer. Everything is
  encrypted. The app remembers the computer's certificate and refuses any other.
- **What it may do.** Only what its role allows, and only while the settings say `control = true`.
  Commands come from the settings, never from a phone.
- **The `owner` role can run anything your user can**, because it can write a command into the settings.
  No one gets it unless you give it.
- **Unlocking the phone** before an action protects a phone left lying around. It is the app that asks:
  a key copied off a phone works without it. `elamond revoke ID` stops a key.
- **The polkit rule is for your user, not only for Elamon.** polkit can't tell them apart, so any
  program you run may then restart the computer and the units the rule names. Leave the rule out if you
  don't want that.
- **What leaves the computer.** Nothing by itself, but for notifications, once you name a topic.
- **Secrets** go in files only you can read (`chmod 600`), which the settings name: `password_file`,
  `token_file`, `topic_file`. Never in the settings: `elamond backup` copies them, and under Nix every
  user can read them.
- **Updates.** `install.sh` and `elamond update` check each download's SHA-256. That catches a damaged
  file, not a forged release: releases aren't signed.
- **A backup is the computer's identity.** Whoever reads one can pose as this computer to its phones.

If the service's key may have been copied, give it a new one. Every phone and browser then pairs
again; delete the older backups, which hold the old key:

```sh
elamond rotate-cert
elamond revoke all
elamond pair
```
