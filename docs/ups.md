# UPSes and power stations

The service can show a UPS or a power station beside the computer and, once you allow it, switch its
outlets and change its settings from the phone. It reads two kinds:

- **a UPS** that [Network UPS Tools](https://networkupstools.org) (NUT) has a driver for, served by
  NUT's `upsd`;
- **an EcoFlow power station**, served by nutflow, a NUT server that talks to it over Bluetooth.

Set up `upsd` or nutflow first, by its own documentation. `elamond` needs only the name the UPS has
there. The computer needs no NUT client.

## Show it

Put this in a drop-in, `~/.config/elamon/elamond.d/ups.toml`:

```toml
[sources.eco]
kind = "nut"
ups = "ups"
```

`eco` is a name you choose. `ups` is the UPS's name on the server, as in `upsc ups@localhost`. For a
server on another computer, add `host = "nas.example.net"`.

Check that it reads:

```sh
elamond check
elamond values eco
```

The second command lists everything the station has:

```
address                                    value    unit  format   role
eco.battery.charge                         99%      %     percent  glance
eco.input.realpower                        206 W    W     watts    glance
eco.outlet.1.realpower                     200 W    W     watts    glance
eco.status                                 On line        text     glance
…
```

The phone gets a new tab, second after Overview. It shows what the station has and leaves out the
rest: status, charge and time left, a timeline of when it was on battery, power in and out, the
battery, each outlet, voltages and temperatures, and graphs.

No tab? The profile's `dashboards` needs `"ups"` in it; the standard one has it.

With `capacity_wh = 2048` (the battery's energy) the service also estimates the draw of a station that
doesn't report it. Every key of a source: [the reference](config.md#upses-and-power-stations-nut).

## Switch outlets and change settings

A phone may do this once all of these hold:

1. control is on ([how](guide.md#your-first-button));
2. the NUT server has a user for elamond, and the source names it;
3. the source lists what phones may run;
4. the phone's role is `admin` or above. `role = "operate"` in the source lets `operate` do it too.

**On the NUT server**, make a user that may do no more than you'll allow. For `upsd`, that is in
`upsd.users`: `instcmds` for the commands (or `ALL`), and `actions = SET` for the settings. For
nutflow, in `/etc/nutflow/nutflow.toml`:

```toml fragment
[nut.users.elamon]
password_file = "/etc/nutflow/elamon.password"   # readable by nutflow's user alone
allow = ["outlet.*.load.*", "beeper.*", "experimental.battery.charge.max", "experimental.output.xboost"]
```

**Put the same password** in a file only you can read. Type it, press Enter, then Ctrl-D:

```sh
(umask 077; cat > ~/.config/elamon/nut.password)
```

**In `ups.toml`**, the source becomes:

```toml
[sources.eco]
kind = "nut"
ups = "ups"
capacity_wh = 2048
user = "elamon"
password_file = "/home/YOUR_USER/.config/elamon/nut.password"
commands = ["outlet.*.load.*", "beeper.*"]
settings = ["experimental.battery.charge.max", "experimental.output.xboost"]
outlets."1".critical = true
```

- `*` stands for any run of characters. `elamond values eco` lists the station's commands and
  settings, and which of them your lists allow.
- `outlets."1".critical = true` marks the outlet **this computer runs from**. Turning it off then has
  to be typed in on the phone, so it can't happen by a slip. So does any command that cuts all the
  power, such as `load.off`.
- The switches and sliders are at the bottom of the station's tab, folded. The phone says *done* once
  the station says it did it, or tells why not, within 25 seconds.
- NUT sends the password unencrypted. Keep a NUT server on another computer on a network you trust.

## Be told when the power goes

The standard rules tell of a UPS on battery, a low battery and a server that doesn't answer. To get
them on the phone, set up [notifications](guide.md#notifications).

## History from before elamond: `upst record`

The service knows a station only from when it runs; before that, the timeline shows *No data*.
`upst record`, from the upst project, is a small service that keeps a journal of each UPS on its own.
Name it in the source, and elamond fills in its history and timeline from there at each start:

```toml more
recorder = "/run/upst/upst.sock"
```

It may be on another computer: `recorder = "nas.example.net"` (port 3494 unless given). If it can't
be reached, the source works without it, and `journalctl --user -u elamond` says so.

## A widget of your own

Any value `elamond values eco` lists can be on a [panel of your own](guide.md#your-own-panel):

```toml
[sources.eco]
kind = "nut"
ups = "ups"

[dashboards.station]
title = "Station"
icon = "battery"
widgets = [
  { type = "status", value = "eco.battery.charger.status", label = "Charger", map = { charging = "Charging", discharging = "Discharging", resting = "Resting" } },
  { type = "graph", values = ["eco.input.realpower", "eco.outlet.1.realpower"], labels = ["In", "Outlet 1"], label = "Power" },
  { type = "timeline", source = "eco", label = "On battery", legend = "both" },
]
```

Then add `"station"` to the profile's `dashboards`.

## On NixOS, with nutflow

Everything on one computer: nutflow serves the station, `upst record` keeps its journal, elamond shows
it. This needs the flakes of nutflow and upst among your inputs (their documentation says how) and
[Elamon's module](nixos.md).

```nix
{ inputs, ... }:
let
  # What phones may run on the station: elamond offers these, and nutflow lets its user do them.
  stationCommands = [ "outlet.*.load.*" "beeper.*" ];
  stationSettings = [
    "experimental.battery.charge.max" "experimental.battery.charge.minimum"
    "experimental.charger.realpower.max" "experimental.output.xboost"
  ];
in
{
  imports = [ inputs.nutflow.nixosModules.default inputs.upst.nixosModules.default ];

  services.nutflow = {
    enable = true;
    stations = [ { name = "ups"; kind = "mock"; } ];   # a simulated station, to try it out
    # A real one, over Bluetooth (nutflow's documentation has the rest):
    # stations = [ { name = "ups"; address = "00:00:5E:00:53:01"; } ];
    # userIdFile = "/run/secrets/ecoflow-user-id";
    users.elamon = {
      passwordFile = "/run/secrets/nut-elamon";
      allow = stationCommands ++ stationSettings;
    };
  };
  # hardware.bluetooth.enable = true;                 # for a real station

  services.upst.enable = true;                         # upst record: /run/upst/upst.sock

  services.elamond.settings = {
    control = true;
    sources.eco = {
      kind = "nut";
      ups = "ups";                                     # its name on nutflow
      capacity_wh = 2048;
      recorder = "/run/upst/upst.sock";
      user = "elamon";
      password_file = "/run/secrets/elamon-nut";
      commands = stationCommands;
      settings = stationSettings;
      outlets."1".critical = true;                     # the outlet this computer runs from
    };
  };
}
```

The password is in two files outside the Nix store (sops-nix, agenix, or written by hand), the same
first line in each:

| File | Read by | Owner and mode |
|---|---|---|
| `/run/secrets/nut-elamon` | nutflow | root, `0400` |
| `/run/secrets/elamon-nut` | elamond, as you | you, `0600` |

With `upsd` instead, NixOS's `power.ups` runs it. Its user is `power.ups.users.elamon`, with
`passwordFile`, `instcmds` and `actions = [ "SET" ]`.

## When the station doesn't answer

| The tab says | Means | Look at |
|---|---|---|
| *Unreachable* | nothing answers at `host` and `port` | is `upsd` or nutflow running? |
| *No data* | the server answers, but has no reading of the UPS | its driver, or the Bluetooth link |
| *Connecting* | the first answer hasn't come yet | wait a few seconds |

| What happens | What to do |
|---|---|
| No switches on the tab | `elamond values eco` marks each command *allowed* or *not in settings*. Then check control and the phone's role. |
| *access denied* | the NUT user may not do it: `instcmds` or `actions` in `upsd.users`, `allow` in nutflow. |
| `elamond check` warns of the password file | it is missing, or others can read it: `chmod 600`. |
