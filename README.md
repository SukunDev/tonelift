# Tonelift

Tonelift is a free, open-source app that enhances the sound of everything you play on Linux.

Website: <https://sukundev.github.io/tonelift/>

![The Tonelift control screen, with effect sliders, a live view of the sound and an equalizer](assets/screenshots/tlift-pro.png)

## What you can do with it

- Pick one of 12 ready-made presets, such as Music, Movies, Gaming or Voice.
- Adjust five effects: Clarity, Ambience, Surround Sound, Dynamic Boost and Bass Boost.
- Fine-tune the sound with an equalizer.
- Compare with the original sound at any time.
- Save your own presets.

Tonelift opens inside the terminal. You can use the mouse or the keyboard.
Your volume keys keep working as usual.

## Will it work on my computer?

You need a 64-bit Intel or AMD PC. Tonelift works on Arch, CachyOS, Debian 13, Fedora 43 and
Ubuntu 26.04. Ubuntu 24.04 is too old.

Other systems need PipeWire and WirePlumber 0.5 or newer, the parts of Linux that handle sound.
The [install guide](https://github.com/SukunDev/tonelift/blob/development/docs/INSTALL.md) has the details.

## Install

The current version, 0.1.0-rc4, is a pre-release. You may run into problems.
All versions are on the [releases page](https://github.com/SukunDev/tonelift/releases).

Paste this into a terminal. It does not need an administrator password.

```sh
curl -LO https://github.com/SukunDev/tonelift/releases/download/v0.1.0-rc4/tonelift-0.1.0-rc4-x86_64-linux.tar.gz
tar xzf tonelift-0.1.0-rc4-x86_64-linux.tar.gz
./tonelift-0.1.0-rc4-x86_64-linux/install.sh
```

Then open Tonelift:

```sh
tlift
```

If the terminal cannot find `tlift`, run `~/.local/bin/tlift` instead.

## First use

Play some music, run `tlift`, and try a few presets. Click the arrows next to the preset name,
drag the sliders, or use these keys:

| Key | What it does |
|---|---|
| `[` and `]` | Previous or next preset |
| `↑` `↓` | Choose a slider |
| `←` `→` | Change its value |
| `b` | Switch between the original and the enhanced sound |
| `space` | Turn the effects on or off |
| `s` | Save your settings as a preset |
| `q` | Close the screen and keep the effects on |
| `Q` | Stop Tonelift |

To have Tonelift start by itself when you log in, run this once:

```sh
systemctl --user enable --now tonelift
```

The [user guide](https://github.com/SukunDev/tonelift/blob/development/docs/USAGE.md) covers everything else.

## Turn it off or remove it

To stop Tonelift, press `Q` (capital) on its screen or run `tlift stop`. Your sound goes back to normal.

To uninstall it:

```sh
~/.local/share/tonelift/uninstall.sh
```

This keeps your settings and presets in case you come back. Add `--purge` to delete them too.

## Get help

Start with the [troubleshooting guide](https://github.com/SukunDev/tonelift/blob/development/docs/TROUBLESHOOTING.md).
If that does not solve it, [open an issue](https://github.com/SukunDev/tonelift/issues).

## For developers

See the [development guide](https://github.com/SukunDev/tonelift/blob/development/docs/DEVELOPMENT.md)
for the code and tests, and the [changelog](CHANGELOG.md) for what changed.

## Credits and license

Tonelift is an independent port of [FxSound](https://github.com/fxsound2/fxsound-app). It is not
affiliated with or endorsed by FxSound LLC. The sound processing code is a derivative of FxSound's
engine, Copyright (C) FxSound LLC.

Licensed under [AGPL-3.0-or-later](LICENSE), the same as FxSound.
