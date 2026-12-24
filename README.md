# Elamon

Watch and control a Linux computer from your Android phone or a browser, live.

- **Elamon**, the Android app (Android 8 and newer). No Google services, no trackers, no ads.
- **elamond**, the Elamon service: a small program on the computer (Linux with systemd, any desktop or
  none). It shows the computer's own counters only to the phones and browsers you paired with it, and
  it has a web page of its own that shows the same as the app.

<p>
  <img src="docs/images/phone-overview.png" width="24%" alt="The app: a computer's Overview, with gauges for the CPU and memory, its two graphics cards and the temperature">
  <img src="docs/images/phone-control.png" width="24%" alt="The app: Control, with the power profile, the computer's own actions and its power buttons">
  <img src="docs/images/phone-ups.png" width="24%" alt="The app: a UPS's tab, its status, its charge and when it ran on battery">
</p>
<p>
  <img src="docs/images/web-overview.png" width="74%" alt="The web page in its dark theme: the side bar and the Overview">
</p>

*The app and the web page watching a laptop. The UPS is a simulated one.*

> **A personal project.** Elamon is made for its author's own use, on NixOS, and what comes next is
> decided by that. Nothing in it is tied to one computer: every change is built and tested on NixOS,
> Debian, Ubuntu, Fedora, Arch and openSUSE Tumbleweed. Use it if it fits. There is no support beyond
> the guide.

## Start

1. **Install the service** on the computer. On any distribution with systemd:

   ```sh
   curl -fsSL https://raw.githubusercontent.com/Elaizes/elamon/main/install.sh | sh
   ```

   Then run, as root, the commands it prints. On NixOS use [the module](docs/nixos.md) instead.

2. **Install the app** on the phone: the `.apk` file of
   [the latest release](https://github.com/Elaizes/elamon/releases/latest). It isn't in any app store.

3. **Pair them.** Run `elamond pair` on the computer, point the phone's camera at the QR code, open the
   link, and answer `y` on the computer.

4. **Look.** The phone opens the computer. For a browser, open the address `elamond pair` prints.

If something doesn't go as said: [the guide, step by step](docs/guide.md#install).

## What it does

**Watch.** The CPU, memory, graphics cards, temperatures, fans, network, storage and battery, with
graphs from the last minutes back to everything kept on disk. Processes, monitors, the system journal.
A UPS or an EcoFlow power station. Any number of your own, from a program, a web service or a file.

**Control**, once the computer's settings allow it. The power profile, lock, sleep, restart, shut down;
media and volume; the services behind your web pages; monitors under Hyprland; a power station's
outlets; and buttons for your own commands. A phone only presses a button; the command is written on
the computer.

**Be told.** A disk filling up, a unit that failed, a UPS on battery, or any value past a limit you set:
kept in a list, and sent to the phone through [ntfy](https://ntfy.sh) if you want.

**Make it yours.** Every screen is a dashboard described in the computer's settings. Change it in an
editor, on the phone or in the browser, or in a text file. The app needs no update for that.

**Decide who may do what.** Each phone and browser has a role, from seeing the basics to changing the
settings. `elamond control off` stops all of them at once.

## How it connects

- Directly, over the local network or a VPN both are on. Nothing goes through anyone's server, except
  notifications, if you set up an ntfy topic.
- Encrypted. Each phone and browser has a key of its own, given at the computer, and the computer can
  revoke it.
- The service runs as your user, without root. It uses about 0.3 % of one CPU core while nobody looks,
  1–2.5 % while someone does, and about 10 MB of memory.

## Documents

| | |
|---|---|
| [User guide](docs/guide.md) | install, pair, your first button, your own panel, and what to do when something doesn't work |
| [Settings reference](docs/config.md) | every key |
| [UPSes and power stations](docs/ups.md) | a UPS or an EcoFlow station |
| [NixOS and Home Manager](docs/nixos.md) | the modules |
| [Protocol](docs/protocol.md) | for writing another client |
| [Development](docs/development.md) | building, tests, how it reads things |

[elamon-tui](https://github.com/Dolfost/elamon-tui) shows the same dashboards in a terminal. It is a
separate project with its own author and releases.

## Versions

From 1.0 on, the settings and the protocol are frozen: 1.x only adds to them. Next is 1.1, with a
certificate that browsers take without a warning. Not planned: a service for Windows or macOS, and app
stores.

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).

Icons: Material Symbols by Google, Apache License 2.0. UPS support uses upst-core, the core of upst
(Apache-2.0), and works with nutflow for EcoFlow stations.
