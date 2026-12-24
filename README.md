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

</div>

---

Wayland has no "run any program as a screensaver" hook like X11's XScreenSaver, so
`waysaver` builds the pieces itself from standard Wayland protocols:

| Command | Protocol | What it does |
|---|---|---|
| `waysaver show` | `wlr-layer-shell` | Draws a fullscreen clock on the overlay layer of every monitor; exits on any key, click, scroll, mouse movement, or touch. |
| `waysaver daemon` | `ext-idle-notify-v1` | Waits for the compositor to report idle, then launches `show`; stops it on resume. Respects idle inhibitors (video players, presentations). |
| `waysaver preview` | none | Renders a single frame to PNG without a compositor — handy for tweaking the look. |

> **Status: early / v0.2.** `waysaver` is a screensaver, **not a screen locker**. It does
> not replace your desktop's lock screen. See [Locking](#locking).

## Features

- **Crisp vector clock face:** seven-segment display with soft glow, slight slant, pulsing colon, seconds progress bar (or digits), and letter-spaced date line.
- **No runtime font dependencies:** `Poppins Light` (SIL OFL 1.1) is embedded straight into the binary.
- **OLED-friendly:** pure black background by default and slow deterministic drift once a minute to help prevent burn-in.
- **Multi-monitor & multi-seat aware:** opens an overlay on every connected output and handles keyboard, pointer, and touch input across seats.
- **Respects idle inhibitors:** uses `ext-idle-notify-v1`'s standard idle notification so videos and presentations keep it away.
- **Tiny footprint:** ~2.2 MB stripped release binary with thin LTO.

## Compatibility

Requires a compositor implementing both `wlr-layer-shell` and `ext-idle-notify-v1`:

| Compositor | Status |
|---|---|
| KDE Plasma 6 (KWin) | **Works** — tested on KDE Plasma 6 (Wayland). |
| Sway | Tested (headless) during development. |
| Hyprland, river, niri, labwc | Expected to work (both protocols are supported). |
| GNOME (Mutter) | **Not supported** — Mutter does not implement `wlr-layer-shell`. |

Tried it on your compositor? Please open a
[**Compatibility report**](https://github.com/ha7shu/waysaver/issues/new?template=compatibility-report.yml)
so this table can be updated.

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

This installs the binary to `~/.local/bin/waysaver`, creates
`~/.config/waysaver/config.toml` (if you don't already have one), and enables the
`systemd` user service so `waysaver daemon` starts automatically at login.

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

`waysaver` reads optional settings from `~/.config/waysaver/config.toml` (or
`$XDG_CONFIG_HOME/waysaver/config.toml`). CLI flags always override values in the file.
See [packaging/config.example.toml](packaging/config.example.toml) for every option:

```toml
timeout = 300
color = "amber"
background = "#000000"
seconds = "bar"
twelve_hour = false
date = true
date_format = "%A · %-d %B %Y"
drift = true      # set to false to keep the clock strictly centered
glow = true
slant = true
pulse_colon = true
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
| `--color <C>` | `amber` | `amber`, `green`, `ice`, `rose`, `violet`, `white`, or `#rrggbb` |
| `--background <C>` | `#000000` | Background colour (black is best for OLED) |
| `--seconds <S>` | `bar` | `bar`, `digits`, or `off` |
| `--twelve-hour` | off | 12-hour clock with an AM/PM label |
| `--no-date` | off | Hide the date line |
| `--date-format <FMT>` | `%A · %-d %B %Y` | `strftime` pattern, shown in upper case |
| `--no-drift` | off | Keep the clock fixed instead of drifting |
| `--no-glow` | off | Turn off the soft glow |
| `--no-slant` | off | Draw upright digits |
| `--steady-colon` | off | Keep the colon lit instead of pulsing |

Month and weekday names are currently English only.

### Other options

| Command | Option | Default | Description |
|---|---|---|---|
| `daemon` | `-t, --timeout <SEC>` | `300` | Seconds of inactivity before starting `show` |
| `preview` | `-o, --out <PATH>` | `preview.png` | Output PNG path |
| `preview` | `--width <PX>` / `--height <PX>` | `1920` / `1080` | Frame dimensions |
| `preview` | `--at <DATETIME>` | now | Fixed local time (`YYYY-MM-DD HH:MM:SS`) |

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

## Project layout

```text
src/main.rs                    CLI (clap): show / daemon / preview + option validation
src/config.rs                  optional ~/.config/waysaver/config.toml parser
src/clock.rs                   seven-segment clock renderer (tiny-skia, no Wayland code)
src/text.rs                    vector text outlines from embedded font (ttf-parser)
src/saver.rs                   layer-shell surfaces, shm buffers, input (smithay-client-toolkit)
src/idle.rs                    idle daemon (wayland-client + ext-idle-notify-v1)
assets/fonts/                  Poppins Light + SIL OFL 1.1 license
packaging/config.example.toml  annotated example configuration
packaging/install.sh           installer / uninstaller for release tarballs and source
packaging/waysaver.service     systemd user unit (for cargo install users)
```

## Roadmap

- [x] Config file (`~/.config/waysaver/config.toml`)
- [x] Automated Linux release tarballs (GitHub Releases) and installer script
- [ ] Verify multi-monitor & fractional scaling on KDE Plasma 6 and other compositors
- [ ] Localised weekday/month names
- [ ] More clock faces (analog, flip, minimal) behind a small `Face` trait
- [ ] Smooth fade in/out
- [ ] Night-time dimming
- [ ] `wp-fractional-scale` + `wp-viewporter` for crisp rendering at fractional scales
- [ ] Packaging: AUR, `.deb`/`.rpm`, crates.io

## Contributing

Issues and pull requests are welcome — see [CONTRIBUTING.md](CONTRIBUTING.md).
Testing `waysaver` on your compositor and filing a
[Compatibility report](https://github.com/ha7shu/waysaver/issues/new?template=compatibility-report.yml)
is especially helpful.

## License

Code: [MIT](LICENSE) © 2026 Harsh Sharma.
Bundled font (`Poppins Light`): © 2020 The Poppins Project Authors, licensed under the
[SIL Open Font License 1.1](assets/fonts/OFL.txt).
