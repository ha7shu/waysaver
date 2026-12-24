<div align="center">

# waysaver

**A small, native Wayland screensaver and clock, written in Rust.**

[![CI](https://github.com/ha7shu/waysaver/actions/workflows/ci.yml/badge.svg)](https://github.com/ha7shu/waysaver/actions/workflows/ci.yml)
[![Version](https://img.shields.io/github/v/tag/ha7shu/waysaver?label=version&color=ffb000)](https://github.com/ha7shu/waysaver/tags)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Rust 1.85+](https://img.shields.io/badge/rust-1.85%2B-orange.svg)](Cargo.toml)
[![Wayland](https://img.shields.io/badge/Wayland-layer--shell%20%2B%20ext--idle--notify-555555.svg)](#compatibility)

[Features](#features) · [Compatibility](#compatibility) · [Install](#install) · [Config](#configuration) · [Usage](#usage) · [Locking](#locking) · [Roadmap](#roadmap)

<br>

<img src="docs/screenshots/amber.png" alt="waysaver amber clock" width="100%">

<table>
  <tr>
    <td align="center" width="33%"><img src="docs/screenshots/ice-12h.png" alt="ice, 12-hour"><br><sub><code>ice</code> · 12-hour with AM/PM</sub></td>
    <td align="center" width="33%"><img src="docs/screenshots/rose-digits.png" alt="rose, seconds digits"><br><sub><code>rose</code> · seconds digits</sub></td>
    <td align="center" width="33%"><img src="docs/screenshots/white-minimal.png" alt="white, minimal"><br><sub><code>white</code> · minimal</sub></td>
  </tr>
</table>
<table>
  <tr>
    <td align="center" width="50%"><img src="docs/screenshots/violet-analog.png" alt="violet, analog"><br><sub><code>violet</code> · analog</sub></td>
    <td align="center" width="50%"><img src="docs/screenshots/amber-flip.png" alt="amber, flip"><br><sub><code>amber</code> · flip</sub></td>
  </tr>
</table>

</div>

---

Wayland has no "run any program as a screensaver" hook like X11's XScreenSaver, so
`waysaver` builds the pieces itself from standard Wayland protocols:

| Command | Protocol | What it does |
|---|---|---|
| `waysaver show` | `wlr-layer-shell` | Draws a fullscreen clock on the overlay layer of every monitor; exits on any key, click, scroll, mouse movement, or touch. |
| `waysaver daemon` | `ext-idle-notify-v1` | Waits for the compositor to report idle, then launches `show`; stops it on resume. Respects idle inhibitors (video players, presentations). |
| `waysaver setup` | none | Interactive configuration wizard (alias: `configure`) with live terminal clock preview, backup & write `config.toml`, and optional `systemd` setup. |
| `waysaver preview` | none | Renders a single frame to PNG without a compositor — handy for tweaking the look. |

> **Status: early / v0.4.** `waysaver` is a screensaver, **not a screen locker**. It does
> not replace your desktop's lock screen. See [Locking](#locking).

## Features

- **Four vector clock faces:** `seven-seg` (soft glow, slight slant, smoothly pulsing colon), `minimal` (clean large typography), `analog` (minimal watch dial with smooth sweep hand), and `flip` (animated split-flap cards with true upper/lower flap folding), all with optional seconds bar/digits/flip card, date line, and battery status.
- **No runtime font dependencies:** `JetBrains Mono NL Light` (SIL OFL 1.1) is embedded straight into the binary, with localized weekday/month names (`LC_ALL` / `LC_TIME` / `LANG`).
- **OLED-friendly:** pure black background, smooth fade-in, brightness & automatic night-time dimming, and slow drift once a minute to help prevent burn-in.
- **Multi-monitor, multi-seat & HiDPI aware:** opens an overlay on every connected output, handles keyboard, pointer, and touch input across seats, and uses `wp-fractional-scale-v1` + `wp-viewporter` when available for crisp fractional scaling.
- **Respects idle inhibitors:** uses `ext-idle-notify-v1`'s standard idle notification so videos and presentations keep it away.
- **Tiny footprint:** ~2.6 MB stripped release binary with thin LTO.

## Compatibility

Requires a compositor implementing both `wlr-layer-shell` and `ext-idle-notify-v1`:

| Compositor | Status |
|---|---|
| KDE Plasma 6 (KWin) | **Works** — tested on KDE Plasma 6 (Wayland). |
| Sway | Tested (headless) during development. |
| Hyprland, river, niri, labwc | Expected to work (both protocols are supported). |
| GNOME (Mutter) | **Not supported** — Mutter does not implement `wlr-layer-shell`. |

Tried it on your compositor? Please open an issue so this table can be updated.

## Install

### Prebuilt release (no Rust needed)

Download the latest Linux tarball (`x86_64` or `aarch64`) from the
[Releases page](https://github.com/ha7shu/waysaver/releases), extract it, and run the
installer:

```sh
tar -xzf waysaver-*-linux-gnu.tar.gz
cd waysaver-*-linux-gnu
./packaging/install.sh
```

This installs the binary to `~/.local/bin/waysaver` and, when run in a terminal,
launches `waysaver setup` to walk you through configuring `~/.config/waysaver/config.toml`
and enabling the `systemd` user service. Pass `--no-setup` for a non-interactive install
(writes the default config and enables the service directly).

To uninstall later (keeping your config file):

```sh
./packaging/install.sh --uninstall
```

### Build from source

Requires **Rust 1.85+** and `libxkbcommon` development headers:

```sh
# Debian / Ubuntu
sudo apt install libxkbcommon-dev pkg-config

# Fedora
sudo dnf install libxkbcommon-devel pkg-config

# Arch Linux
sudo pacman -S libxkbcommon pkgconf
```

Then clone and install:

```sh
git clone https://github.com/ha7shu/waysaver.git && cd waysaver
./packaging/install.sh        # builds, installs to ~/.local/bin, sets up config + systemd
```

Or install with Cargo alone (without creating the config or systemd service):

```sh
cargo install --path .        # installs to ~/.cargo/bin/waysaver
```

## Configuration

Run the interactive setup wizard (like `p10k configure`) to pick your clock face,
colors, date format, dimming, effects, idle timeout, and `systemd` service with a live
preview right in your terminal:

```sh
waysaver setup        # alias: waysaver configure
```

`waysaver` reads optional settings from `~/.config/waysaver/config.toml` (or
`$XDG_CONFIG_HOME/waysaver/config.toml`). CLI flags always override values in the file.
See [packaging/config.example.toml](packaging/config.example.toml) for every option:

```toml
timeout = 300
face = "seven-seg"  # or "minimal", "analog", "flip"
color = "amber"
background = "#000000"
brightness = 1.0
# night_dim = 0.35
night_hours = "22:00-07:00"
seconds = "bar"
twelve_hour = false
date = true
date_format = "%A · %-d %B %Y"
battery = false
drift = true        # set to false to keep the clock strictly centered
glow = true
slant = true
pulse_colon = true
fade = true
```

## Usage

```sh
waysaver show                               # try it now; press any key to quit
waysaver show --color ice --twelve-hour --seconds digits
waysaver daemon --timeout 300               # start after 5 minutes idle
waysaver daemon -t 120 -- --color rose      # options after `--` go to `show`
waysaver preview --out clock.png            # render a PNG, no Wayland needed
waysaver preview --at '2026-12-24 21:47:18' --out clock.png
```

### Style options (`show`, `preview`, and after `--` in `daemon`)

| Option | Default | Description |
|---|---|---|
| `--face <F>` | `seven-seg` | `seven-seg`, `minimal`, `analog`, or `flip` |
| `--color <C>` | `amber` | `amber`, `green`, `ice`, `rose`, `violet`, `white`, or `#rrggbb` |
| `--background <C>` | `#000000` | Background colour (black is best for OLED) |
| `--brightness <N>` | `1.0` | Overall brightness multiplier (`0.05`–`1.0`) |
| `--night-dim <N>` | off | Extra brightness multiplier during `--night-hours` |
| `--night-hours <W>` | `22:00-07:00` | Local night window (`HH:MM-HH:MM`) |
| `--seconds <S>` | `bar` | `bar`, `digits`, `flip`, or `off` |
| `--twelve-hour` | off | 12-hour clock with an AM/PM label |
| `--no-date` | off | Hide the date line |
| `--date-format <FMT>` | `%A · %-d %B %Y` | `strftime` pattern, shown in upper case |
| `--show-battery` | off | Show laptop battery percentage below the date |
| `--no-drift` | off | Keep the clock fixed instead of drifting |
| `--no-glow` | off | Turn off the soft glow (`seven-seg`) |
| `--no-slant` | off | Draw upright digits (`seven-seg`) |
| `--steady-colon` | off | Keep the colon lit instead of pulsing |
| `--no-fade` | off | Disable fade-in when `show` opens |

Weekday and month names automatically follow `LC_ALL` / `LC_TIME` / `LANG` for 14 European
languages (including `de`, `fr`, `es`, `it`, `pt`, `nl`, `pl`, `sv`, `da`, `no`/`nb`,
`fi`, `tr`, `ru`, `uk`), falling back to English otherwise.

### Other options

| Command | Option | Default | Description |
|---|---|---|---|
| `daemon` | `-t, --timeout <SEC>` | `300` | Seconds of inactivity before starting `show` |
| `preview` | `-o, --out <PATH>` | `preview.png` | Output PNG path |
| `preview` | `--width <PX>` / `--height <PX>` | `1920` / `1080` | Frame dimensions |
| `preview` | `--at <DATETIME>` | now | Fixed local time (`YYYY-MM-DD HH:MM:SS`) |
| `preview` | `--flip-progress <N>` | off | Render a mid-flip animation frame (`0.0`–`1.0`) |

Options after `--` in `waysaver daemon` are validated immediately at startup.

### Run at login (systemd user service)

`./packaging/install.sh` sets this up automatically. If you installed with `cargo install`
instead:

```sh
mkdir -p ~/.config/systemd/user
cp packaging/waysaver.service ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now waysaver.service
```

Edit `~/.config/waysaver/config.toml` to change the timeout or look (then restart the
service with `systemctl --user restart waysaver.service` if you changed `timeout`).

## Locking

`waysaver` only draws the screensaver. To lock your session too, either set your
desktop's lock timer *longer* than `--timeout` (e.g. in KDE: System Settings → Screen
Locking → "Lock screen automatically after"), or trigger `loginctl lock-session` separately.

## Roadmap

- [x] Config file (`~/.config/waysaver/config.toml`)
- [x] Automated Linux release tarballs (GitHub Releases) and installer script
- [x] Localised weekday/month names (`LC_TIME` for common Latin/Cyrillic locales)
- [x] Minimal text clock face (`--face minimal`)
- [x] Smooth fade-in and brightness / night-time dimming
- [x] Optional laptop battery line (`--show-battery`)
- [x] Interactive setup wizard (`waysaver setup` / `configure`) with live Kitty PNG & Braille preview
- [x] More clock faces (`analog`, `flip`)
- [ ] Verify multi-monitor & fractional scaling on KDE Plasma 6 and other compositors
- [x] `wp-fractional-scale` + `wp-viewporter` for crisp rendering at fractional scales
- [ ] Packaging: AUR, `.deb`/`.rpm`, crates.io

## Contributing

Issues and pull requests are welcome — especially reports from other compositors.

## License

Code: [MIT](LICENSE) © 2026 Harsh Sharma.
Bundled font (`JetBrains Mono NL Light`): © 2020 The JetBrains Mono Project Authors, licensed under the
[SIL Open Font License 1.1](assets/fonts/OFL.txt).
