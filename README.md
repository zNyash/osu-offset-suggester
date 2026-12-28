<div align="center">

# osu! Offset Suggester

**Tells you what offset to use in osu! stable, based on your own hits.**

[![Latest release](https://img.shields.io/github/v/release/zNyash/osu-offset-suggester?style=flat-square&color=e8a0bf&label=release)](https://github.com/zNyash/osu-offset-suggester/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/zNyash/osu-offset-suggester/total?style=flat-square&color=e8a0bf)](https://github.com/zNyash/osu-offset-suggester/releases)
[![Windows | Linux](https://img.shields.io/badge/platform-Windows%20%7C%20Linux-e8a0bf?style=flat-square)](#install)
[![License: GPL-3.0](https://img.shields.io/github/license/zNyash/osu-offset-suggester?style=flat-square&color=e8a0bf)](LICENSE)

[![Download for Windows](https://img.shields.io/badge/Download_for-Windows-2b2b2b?style=for-the-badge)](https://github.com/zNyash/osu-offset-suggester/releases/latest)
[![Download for Linux](https://img.shields.io/badge/Download_for-Linux-2b2b2b?style=for-the-badge)](https://github.com/zNyash/osu-offset-suggester/releases/latest)

</div>

## What is it?

Basically, it's a small terminal app that you leave open while you play. It looks at how early or late you hit, and
gives you two numbers:

- **Global offset:** the one in osu!'s settings, averaged over your last 50 plays.
- **Local offset:** the one for the map you're on, from your last play on it.

It also shows your hit errors live, and a list of your recent plays.

## Install

Grab the file for your system from the [latest release](https://github.com/zNyash/osu-offset-suggester/releases/latest),
extract it and run it in a terminal. That's it, there's nothing else to install.

On Arch, you can build it as a package instead, so it shows up in your launcher:

```sh
git clone https://github.com/zNyash/osu-offset-suggester
cd osu-offset-suggester/packaging/arch
makepkg -si
```

## How to use it

1. Open it, and open osu!. The order doesn't matter.
2. Play. A play counts once you have 50 hits, not counting 50s and misses, even if you fail or quit.
3. Set the number next to **Apply** in osu!. The more you play, the better the global one gets.

Only osu!standard plays count. Relax, Auto, Cinema and Autopilot don't, but you can turn Autopilot on in the settings.

| Key | What it does |
|---|---|
| `s` | Settings, like how many plays to use |
| `g` | Reset the global history |
| `m` | Reset the map you're on |
| `a` | Reset all maps |
| `q` | Quit |

The global history is saved, but the per-map one starts empty every time you open the app.

If something looks off, [open an issue](https://github.com/zNyash/osu-offset-suggester/issues) and tell me.

## License

GPL-3.0-or-later, see [LICENSE](LICENSE).
