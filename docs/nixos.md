# NixOS and Home Manager

The flake has a module for each. They run the service, hold the settings and check them as you build.

Add the flake to your inputs:

```nix
inputs.elamon = {
  url = "github:Elaizes/elamon";
  inputs.nixpkgs.follows = "nixpkgs";
};
```

## NixOS

```nix
{ inputs, ... }:
{
  imports = [ inputs.elamon.nixosModules.default ];

  services.elamond = {
    enable = true;        # runs for everyone who logs in
    openFirewall = true;  # TCP 47823, and UDP 5353 for discovery
  };
  users.users.YOUR_USER.linger = true;  # keeps it running while you're logged out
}
```

Rebuild, then go on with [the app](guide.md#the-app).

| Option of `services.elamond` | |
|---|---|
| `enable` | run the service for the people who log in, never for system users |
| `users` | only these users run it; empty means every regular user. One user's service holds the port at a time |
| `package` | the service's package |
| `settings` | [the settings](#settings), for every user's service |
| `defaults` | read-only: the settings elamond starts with |
| `openFirewall` | open the port (`settings.port`) and UDP 5353 (unless `settings.mdns = false`). Works without `enable` |
| `firewallInterfaces` | with `openFirewall`, on these interfaces only; UDP 5353 not on those named like a VPN's (`tailscale*`, `wg*`, `tun*`…) |
| `control.users`, `control.units`, `control.multipleSessions` | [the polkit rule](#polkit) |
| `ddcutil` | put `ddcutil` where the service finds it, for an external monitor's brightness. It also needs `hardware.i2c.enable = true;` and your user in the `i2c` group |

## Home Manager

```nix
{ inputs, ... }:
{
  imports = [ inputs.elamon.homeModules.default ];
  services.elamond.enable = true;
}
```

It has `enable`, `package`, `settings`, `defaults` and `ddcutil`, as above, for one user. The rest is
the system's:

- **on NixOS**: `services.elamond.openFirewall = true;` and `services.elamond.control` in the system's
  configuration work without `enable`. If you change `settings.port`, set the same one there.
- **elsewhere**: `elamond setup` prints what needs root and leaves the unit to Home Manager.

An `elamond.toml` of your own in `~/.config/elamon` stops `home-manager switch`: move it into
`elamond.d/`.

## Settings

`services.elamond.settings` is the TOML of [the reference](config.md) as Nix: `[dashboards.mine]`
is `dashboards.mine`, `[[dashboards.mine.widgets]]` a list of attribute sets. It already holds the
settings elamond starts with. Write only what differs:

```nix
{ config, pkgs, ... }:
{
  services.elamond.settings = {
    control = true;

    links.jellyfin = {
      name = "Jellyfin";
      url = "http://{host}:8096";
      unit = "jellyfin.service";
      scope = "system";
    };

    actions.backup = {
      name = "Back up";
      command = [ "${pkgs.writeShellScript "backup" ''
        echo "your backup goes here"
      ''}" ];
    };

    dashboards.mine = {
      title = "Mine";
      icon = "gauge";
      widgets = [
        { type = "gauge"; value = "cpu.usage"; label = "CPU"; }
        { type = "button"; action = "backup"; label = "Back up"; }
      ];
    };

    # A standard dashboard with one widget more:
    dashboards.overview.widgets =
      config.services.elamond.defaults.dashboards.overview.widgets
      ++ [ { type = "value"; value = "system.uptime"; label = "Uptime"; } ];

    # The whole list of tabs: it replaces the standard one.
    profiles.default.dashboards = [ "overview" "ups" "processes" "sensors" "control" "mine" ];
  };
}
```

- A mistake fails the build and names the line. A change restarts the service.
- **No secrets here**: every user can read the Nix store. Name a file instead (`password_file`,
  `token_file`, `topic_file`).
- To leave a standard part out, use `lib.mkForce` on its table.

**Files of your own still work.** The drop-ins in `~/.config/elamon/elamond.d/` are read after the Nix
settings. The service writes `phones.toml` there, and the dashboard editor `zz-editor.toml`, so each
phone has its profile and the editor works. `elamond edit ~/.config/elamon/elamond.d/mine.toml` is the
quick way to try something before you put it into Nix.

With Home Manager you can link a drop-in from your configuration. Link single files, not the folder,
which the service has to write to:

```nix
xdg.configFile."elamon/elamond.d/mine.toml".source = ./elamon/mine.toml;
```

Under the NixOS module, an `elamond.toml` of your own is read right after the module's settings, as a
drop-in would be. The module names its settings in the `ELAMON_CONFIG` variable, so `elamond check` and
the other commands read them too.

## polkit

Restarting, sleeping, shutting down, the power profile and **system** units need polkit's permission.
The module writes the rule:

```nix
services.elamond.control = {
  users = [ "YOUR_USER" ];
  units = [ "nginx.service" ];   # only for links in a user's drop-in
  # multipleSessions = true;     # also while other users are logged in, ending their sessions
};
```

- Links in `settings` with `scope = "system"` are in the rule by themselves.
- The rule holds for every program these users run, not only for elamond: polkit can't tell them
  apart.

## Update

`nix flake update elamon`, then rebuild. The standard dashboards and rules follow the new version; what
you set stays as it was.

## Nix on another distribution

Without Home Manager:

```sh
nix profile install github:Elaizes/elamon
systemctl --user link ~/.nix-profile/lib/systemd/user/elamond.service
systemctl --user enable --now elamond
elamond setup
```

The last command prints what needs root. The settings are files, as on any distribution.
