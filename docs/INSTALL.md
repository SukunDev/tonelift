# Installing Tonelift

Tonelift runs on Linux with PipeWire. You need:

| What | Why | Arch / CachyOS | Debian / Ubuntu | Fedora |
|---|---|---|---|---|
| PipeWire 1.0+ | audio | `pipewire` | `pipewire` | `pipewire` |
| WirePlumber 0.5+ | puts Tonelift between the apps and your device | `wireplumber` | `wireplumber` | `wireplumber` |
| pipewire-pulse | `pactl`, device switching | `pipewire-pulse` | `pipewire-pulse` | `pipewire-pulseaudio` |
| libpipewire | linked by Tonelift | (in `pipewire`) | `libpipewire-0.3-0` | (in `pipewire-libs`) |

Arch, Debian 13, Fedora 43 and Ubuntu 26.04 have WirePlumber 0.5. **Ubuntu 24.04 has 0.4, with
which Tonelift runs but cannot reach your apps' audio**; `tlift status` then says so.
(`wireplumber --version` shows yours.) `pw-metadata` and `pw-cli` must be there too; Debian and
Ubuntu have them in `pipewire-bin`, Fedora in `pipewire-utils`.

The release archive is for x86_64 and needs glibc 2.39 or newer.

To build from source you also need Rust 1.89 or newer, `clang`, `pkg-config` and the
PipeWire headers (`libpipewire-0.3-dev` on Debian/Ubuntu, `pipewire-devel` on Fedora; Arch
ships them in `pipewire`).

## From a release archive

```sh
tar xzf tonelift-0.1.0-x86_64-linux.tar.gz
cd tonelift-0.1.0-x86_64-linux
sha256sum -c ../tonelift-0.1.0-x86_64-linux.tar.gz.sha256   # optional
./install.sh
```

## From source

```sh
packaging/install.sh            # builds a release binary, then installs it
```

To make a release archive yourself: `packaging/dist.sh` (writes `target/dist/`). Its
binary needs your system's glibc or newer; `packaging/dist.sh --portable` builds in a Debian 13
container instead (needs Docker), for a binary that runs on other distributions.

## What gets installed

`install.sh` installs into `~/.local` by default, with no root needed:

| File | |
|---|---|
| `~/.local/bin/tlift` | the program |
| `~/.local/share/systemd/user/tonelift.service` | the systemd user service, **not enabled** |
| `~/.local/share/doc/tonelift/` | these documents |
| `~/.local/share/tonelift/uninstall.sh` | the uninstaller |
| `~/.local/share/tonelift/installed-files` | what was installed, for upgrades and uninstalling |

`--prefix /usr/local` (with `sudo`) installs for every user; the service then goes to
`/usr/local/lib/systemd/user/`. `--destdir DIR` stages the files for a distribution
package without touching the system. `--no-service` leaves the unit out.

If `~/.local/bin` is not in your `PATH`, the installer says so.

## Starting Tonelift

Run `tlift` to open the UI; it starts the audio daemon. Or start it without the UI:
`tlift start`. Either way, everything you play goes through Tonelift while its power is on.
Your device stays the default output, so the system volume works on it as usual.

**With your session (optional).** The installer puts the service in place but does not
turn it on, because that routes your audio through Tonelift at every login. When you want it:

```sh
systemctl --user enable --now tonelift
```

(`./install.sh --enable-service` does the same at install time.) Once the service is
enabled, `tlift`, `tlift start` and `tlift restart` go through systemd, so there is only ever
one daemon. `tlift stop` stops it until the next login or `systemctl --user start tonelift`.

## Upgrading

Run the new version's `install.sh` the same way. It replaces the program and the files
from the previous install, and removes files the new version no longer has. It never
touches your settings or presets.

A running Tonelift keeps the old version until it restarts. The installer tells you to restart
it (`tlift restart`, or `systemctl --user restart tonelift` for the service), and does not do it
itself, because a restart briefly hands audio back to your device.

## Your settings and presets

They live outside the installation and survive upgrades and uninstalls. The installer and
uninstaller only ever delete files listed in their manifest *and* inside the installation
(never anything under `~/.config/tonelift` or `~/.local/state/tonelift`), so even a damaged manifest
cannot remove them. Saving a preset under the name of another of your presets asks first
(the UI asks for a second Enter; the CLI needs `tlift preset save --force`).

| | |
|---|---|
| `~/.config/tonelift/settings.toml` | the last state: sound, preset, power, device, channels |
| `~/.config/tonelift/presets/*.toml` | your presets |
| `~/.local/state/tonelift/daemon.log` | the log of a daemon started with `tlift start` |
| `~/.local/state/tonelift/audit.log` | who changed what, and when (private, `0600`) |

Back them up by copying `~/.config/tonelift`. A newer Tonelift reads an older `settings.toml`
(missing values get defaults); if it cannot read one at all, it renames it to
`settings.toml.bad` (an older `.bad` is kept, the new one gets a timestamp) and starts
from defaults instead of failing. If it cannot even rename it, it leaves the file alone
and does not save over it. Settings an older Tonelift does not know about are dropped when it
saves, so going back to an older version can lose them.

Permissions: the files are created with your umask (usually readable by others; they hold
no secrets, just sound settings and device names), or `0600` under the systemd service,
which sets `UMask=0077`. A permission you set yourself is kept when Tonelift rewrites a file.
The daemon's socket is `0600` in a `0700` folder, and the daemon also checks that every
client runs as you.

## Uninstalling

```sh
~/.local/share/tonelift/uninstall.sh
```

It stops Tonelift first, so audio goes straight back to your device, disables the service if
it is this installation's, and removes the installed files. Your settings and presets
stay, so a reinstall picks them up. To delete them too: `uninstall.sh --purge` (it asks
first).

## Status bars

See [STATUS-BAR.md](STATUS-BAR.md) for Waybar, Polybar and i3blocks.

## Problems

See [TROUBLESHOOTING.md](TROUBLESHOOTING.md).
