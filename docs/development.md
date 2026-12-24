# Building and testing Elamon

| Folder | What |
|---|---|
| `elamond/` | the service, in Rust; `src/starter.toml`, `dashboards.toml` and `events.toml` are the settings it starts with |
| `elamond/web/` | the web page: plain HTML, CSS and JavaScript, built into the service as it is |
| `elamond/fixtures/` | protocol messages that the service, the app and the page are all tested against |
| `app/` | the Android app, in Kotlin with Compose |
| `maestro/` | tests of the app on an emulator |
| `nix/`, `flake.nix` | the package, the modules and their VM tests |
| `docs/` | these documents; their examples are tested too |

## Build from source

The service needs git, a C compiler and Rust 1.89 or newer.

| System | Build tools |
|---|---|
| Fedora | `sudo dnf install git cargo gcc` |
| Arch | `sudo pacman -S --needed git rust base-devel` |
| openSUSE | `sudo zypper install git cargo gcc` |
| Debian, Ubuntu | `sudo apt install git build-essential curl`, then Rust from [rustup](https://rustup.rs): theirs is too old |

```sh
git clone https://github.com/Elaizes/elamon.git
cd elamon/elamond
cargo build --release
install -Dm755 target/release/elamond ~/.local/bin/elamond
~/.local/bin/elamond setup
```

With Nix, `nix develop` has everything, for the app too:

```sh
nix develop -c ./gradlew assembleRelease     # the app: app/build/outputs/apk/release/
nix develop -c bash -c 'cd elamond && cargo build --release'
nix build .#elamond                          # the service's package
```

Without Nix, the app needs Android SDK 37 and JDK 17. A release build is signed when
`~/.android/elamon-release.properties` (or the file `-Pelamon.signing` names) gives `storeFile`,
`storePassword`, `keyAlias` and `keyPassword`; otherwise it stays unsigned.

## Tests

```sh
nix develop -c bash -c 'cd elamond && cargo test'        # the service, the fixtures, the documents
nix develop -c ./gradlew :app:testDebugUnitTest          # the app, against the same fixtures
nix develop -c node --test elamond/web/test/*.test.mjs   # the web page
nix develop -c tsc -p elamond/web/jsconfig.json          # its types
nix develop .#browser -c elamond/web/test/browser.sh     # the page in a headless Chromium
nix flake check                                          # VM tests: the module, a UPS, sources, events, monitors, the page
```

The app on an emulator, against a throwaway service:

```sh
nix develop .#emulator                 # an emulator and adb; start it first (maestro is in nixpkgs)
(cd elamond && cargo build --locked && cargo build --locked --example demo_upsd)
./gradlew :app:assembleDebug
maestro/run.sh                         # every scenario but tile-restart
maestro/run.sh look tile               # only these
maestro/run.sh all tile-restart        # everything, before a release
```

`run.sh` builds nothing itself, and its first lines describe its variables. On a real phone it needs
`--yes-real-phone`, and it wipes the debug app's data there.

**Examples in the documents.** `cargo test` reads each TOML example as settings. The word after the
fence says how: `toml` alone is a drop-in over the starting settings; `toml more` goes on in the same
file as the example before it; `toml fragment` isn't read. The same tests check that every `elamond`
command named exists, and that links and section titles, in the documents and in the code, lead
somewhere. So name a section by its title, never by a number.

## How it reads things

- NVIDIA cards are read through NVML, AMD and Intel through sysfs. A card that powered itself down is
  left asleep. An idle NVIDIA card is asked once a minute, so that it can power down.
- Intel graphics don't report their load without extra privileges; the app shows the clock.
- GPU use per process comes from the kernel's DRM fdinfo, so it covers your own processes only.
- Power, power profiles and units go through D-Bus (logind, power-profiles-daemon, systemd), media
  through MPRIS, the volume through `wpctl` or `pactl`.
- Monitors go through Hyprland's `hyprctl`, a laptop panel's brightness through logind, an external
  monitor's through `ddcutil`.
- A monitor's current mode is read from the GPU's DRM node, opened for a moment. Without a compositor,
  whoever opens it first becomes its DRM master, so the service closes it right away.
- A UPS is read over NUT's network protocol, with upst-core.
- Web requests (sources, ntfy) go through the system's `curl`, secrets on its input and never among its
  arguments. The journal comes from `journalctl`.
- The page runs only its own scripts, by its Content-Security-Policy. A browser's key is in an HttpOnly
  cookie the scripts can't read.
