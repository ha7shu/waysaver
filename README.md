<div align="center">

# waysaver

**A small, native Wayland screensaver and clock, written in Rust.**

[![CI](https://github.com/ha7shu/waysaver/actions/workflows/ci.yml/badge.svg)](https://github.com/ha7shu/waysaver/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/tag/ha7shu/waysaver?label=release&color=ffb000)](https://github.com/ha7shu/waysaver/releases)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Rust 1.85+](https://img.shields.io/badge/rust-1.85%2B-orange.svg)](Cargo.toml)
[![Wayland](https://img.shields.io/badge/Wayland-layer--shell%20%2B%20ext--idle--notify-555555.svg)](#compatibility)

[Features](#features) · [Install](#install) · [Setup](#configuration) · [Usage](#usage) · [Compatibility](#compatibility) · [Roadmap](#roadmap)

<br>

<img src="docs/screenshots/amber.png" alt="waysaver amber seven-segment clock" width="100%">

<table>
  <tr>
    <td align="center" width="33%"><img src="docs/screenshots/ice-12h.png" alt="ice, 12-hour clock"><br><sub><code>ice</code> · 12-hour with AM/PM</sub></td>
    <td align="center" width="33%"><img src="docs/screenshots/rose-digits.png" alt="rose, seconds digits"><br><sub><code>rose</code> · seconds digits</sub></td>
    <td align="center" width="33%"><img src="docs/screenshots/white-minimal.png" alt="white, minimal face"><br><sub><code>white</code> · minimal</sub></td>
  </tr>
</table>
<table>
  <tr>
    <td align="center" width="50%"><img src="docs/screenshots/violet-analog.png" alt="violet, analog dial"><br><sub><code>violet</code> · analog</sub></td>
    <td align="center" width="50%"><img src="docs/screenshots/amber-flip.png" alt="amber, split-flap cards"><br><sub><code>amber</code> · flip</sub></td>
  </tr>
</table>

</div>

---

Wayland has no XScreenSaver-style hook for arbitrary screensavers, so `waysaver` uses standard Wayland protocols directly:

| Command | Protocol | Purpose |
|---|---|---|
| `waysaver show` | `wlr-layer-shell` | Fullscreen overlay clock on every monitor; exits on any input. |
| `waysaver daemon` | `ext-idle-notify-v1` | Launches `show` on idle and closes it on resume; respects Wayland, D-Bus/logind, MPRIS2 media, and active audio inhibitors. |
| `waysaver setup` | — | Interactive wizard (alias: `configure`) with live terminal preview, `.bak` backups, and optional `systemd` setup. |
| `waysaver preview` | — | Renders a single PNG frame with no compositor required. |

> **Note:** `waysaver` is a screensaver, **not a screen locker**. See [Locking](#locking).

## Features

- **Four vector clock faces & 6 theme presets:** `seven-seg` (soft glow, slant, breathing colon), `minimal` (clean large typography), `analog` (minimal dial with continuous sweep hand), and `flip` (animated split-flap cards with true upper/lower flap folding), plus presets (`retro-amber`, `braun`, `airport`, `minimal-ice`, `phosphor`, `nightstand`).
- **Flexible seconds & countdown timer:** sweeping progress `bar`, numeric `digits`, animated split-flap `flip` card (below or inline beside minutes in `flip` mode), `off`, and session `--timer` countdowns (e.g. `25m`, `1h30m`, `05:30`).
- **Interactive terminal setup:** `waysaver setup` shows live inline PNG previews (Kitty protocol on Konsole, Kitty, Ghostty, WezTerm) or crisp 2×4 Unicode Braille elsewhere.
- **OLED-friendly & battery-aware:** pure black default, 550 ms fade-in, brightness, night-time dimming & red tint, subtle `stars` ambient mode, configurable fade-relocate drift & label scale, live `config.toml` reload in `daemon`, and smart 60/30/1 Hz pacing (continuous animations drop to 1 Hz when discharging on battery).
- **Zero runtime font deps:** embeds `JetBrains Mono NL Light` (SIL OFL 1.1) with localized dates for 14 languages via `LC_ALL` / `LC_TIME` / `LANG`.
- **Multi-monitor & HiDPI ready:** per-output overlay surfaces, multi-seat input dismissal, optional `wp-fractional-scale-v1` + `wp-viewporter` support, and a ~2.6 MB stripped release binary.

## Install

### Prebuilt release (no Rust needed)

Download the Linux tarball (`x86_64` or `aarch64`) from [Releases](https://github.com/ha7shu/waysaver/releases):

```sh
tar -xzf waysaver-*-linux-gnu.tar.gz
cd waysaver-*-linux-gnu
./packaging/install.sh          # installs to ~/.local/bin, launches interactive setup
```

Pass `--no-setup` for a non-interactive install (writes the default config and enables `waysaver.service`), or `--uninstall` to remove the binary and service while keeping your config.

### Build from source

Requires **Rust 1.85+** and `libxkbcommon` headers:

```sh
# Debian / Ubuntu
sudo apt install libxkbcommon-dev pkg-config

# Fedora
sudo dnf install libxkbcommon-devel pkg-config

# Arch Linux
sudo pacman -S libxkbcommon pkgconf
```

```sh
git clone https://github.com/ha7shu/waysaver.git && cd waysaver
./packaging/install.sh        # builds release, installs to ~/.local/bin, launches setup
```

Or install with Cargo alone:

```sh
cargo install --path .        # installs to ~/.cargo/bin/waysaver
```

## Configuration

Launch the interactive wizard to configure every option visually:

```sh
waysaver setup                # alias: waysaver configure
```

Settings are stored in `~/.config/waysaver/config.toml` (or `$XDG_CONFIG_HOME/waysaver/config.toml`). CLI flags always override the file. See [config.example.toml](packaging/config.example.toml) for the full annotated template:

```toml
timeout = 300
# theme = "retro-amber"       # retro-amber, braun, airport, minimal-ice, phosphor, nightstand
face = "seven-seg"            # seven-seg, minimal, analog, or flip
color = "amber"               # amber, green, ice, rose, violet, white, or #rrggbb
background = "#000000"
brightness = 1.0
# night_dim = 0.35
# night_color = "#ff3b30"
night_hours = "22:00-07:00"
ambient = "none"              # none or stars
seconds = "bar"               # bar, digits, flip, or off
flip_seconds_inline = false   # in flip mode with seconds = "flip", place beside minutes
twelve_hour = false
date = true
date_format = "%A · %-d %B %Y"
battery = false
drift = true                  # false keeps the clock fixed at center
drift_amount = 0.028          # max drift per axis as fraction of screen (0.0–0.10)
scale = 1.0                   # text scale for date, battery, and AM/PM (0.6–1.6)
glow = true
slant = true
pulse_colon = true
fade = true
inhibit_media = true          # defer while MPRIS2 players (VLC, browsers) are playing
inhibit_audio = true          # defer while unmuted non-event audio streams are active
```

`waysaver daemon` polls `config.toml` for changes every 2 seconds and reloads `timeout` live without a restart (style updates apply automatically the next time `waysaver show` opens).

## Usage

```sh
waysaver show                                           # try it now; any input closes it
waysaver show --theme airport                           # flip cards with inline seconds
waysaver show --timer 25m --face seven-seg              # countdown timer mode
waysaver daemon --timeout 300                           # start after 5 min idle
waysaver daemon -t 120 -- --face analog --color violet  # args after `--` pass to `show`
waysaver preview --out clock.png                        # render PNG, no Wayland needed
waysaver preview --theme airport --flip-progress 0.35 --out mid-flip.png
```

<details>
<summary><strong>All CLI flags</strong></summary>

#### Style options (`show`, `preview`, and after `--` in `daemon`)

| Option | Default | Description |
|---|---|---|
| `--theme <T>` | none | `retro-amber`, `braun`, `airport`, `minimal-ice`, `phosphor`, or `nightstand` |
| `--face <F>` | `seven-seg` | `seven-seg`, `minimal`, `analog`, or `flip` |
| `--color <C>` | `amber` | `amber`, `green`, `ice`, `rose`, `violet`, `white`, or `#rrggbb` |
| `--background <C>` | `#000000` | Background colour (pure black is best for OLED) |
| `--brightness <N>` | `1.0` | Overall brightness multiplier (`0.05`–`1.0`) |
| `--night-dim <N>` | off | Extra brightness multiplier during `--night-hours` |
| `--night-color <C>` | off | Accent colour override during `--night-hours` (e.g. `#ff3b30`) |
| `--night-hours <W>` | `22:00-07:00` | Local night window (`HH:MM-HH:MM`) |
| `--ambient <A>` | `none` | Subtle OLED-safe background effect (`none` or `stars`) |
| `--seconds <S>` | `bar` | `bar`, `digits`, `flip`, or `off` |
| `--flip-seconds-inline` | off | In `flip` mode with `--seconds flip`, place seconds beside minutes |
| `--twelve-hour` | off | 12-hour clock with AM/PM label |
| `--no-date` | off | Hide the date line |
| `--date-format <FMT>` | `%A · %-d %B %Y` | `strftime` pattern, displayed in upper case |
| `--show-battery` | off | Show laptop battery percentage below the date |
| `--no-drift` | off | Keep the clock fixed at center |
| `--drift-amount <N>` | `0.028` | Max drift per axis as a fraction of screen dimensions (`0.0`–`0.10`) |
| `--scale <N>` | `1.0` | Text scale multiplier for date, battery, and AM/PM (`0.6`–`1.6`) |
| `--no-glow` | off | Disable soft glow (`seven-seg`) |
| `--no-slant` | off | Draw upright digits (`seven-seg`) |
| `--steady-colon` | off | Keep the colon lit instead of breathing (`seven-seg`, `minimal`) |
| `--no-fade` | off | Disable fade-in when `show` opens |
| `--timer <DUR>` | off | Countdown timer instead of wall clock (`90s`, `25m`, `1h30m`, `05:30`) |

Supported `LC_TIME` locales: `de`, `fr`, `es`, `it`, `pt`, `nl`, `pl`, `sv`, `da`, `no`/`nb`, `fi`, `tr`, `ru`, `uk` (falls back to English otherwise).

#### Subcommand options

| Command | Option | Default | Description |
|---|---|---|---|
| `daemon` | `-t, --timeout <SEC>` | `300` | Idle seconds before launching `show` |
| `daemon` | `--no-inhibit-media` | off | Allow starting even while MPRIS2 players report `Playing` |
| `daemon` | `--no-inhibit-audio` | off | Allow starting even while non-event audio streams are active |
| `preview` | `-o, --out <PATH>` | `preview.png` | Output PNG path |
| `preview` | `--width <PX>` / `--height <PX>` | `1920` / `1080` | Frame dimensions |
| `preview` | `--at <DATETIME>` | now | Fixed local time (`YYYY-MM-DD HH:MM:SS`) |
| `preview` | `--flip-progress <N>` | off | Render a mid-flip animation frame (`0.0`–`1.0`) |
| `setup` | `--config <PATH>` | XDG default | Target config file path |
| `setup` | `--no-systemd` | off | Skip `systemd` user unit setup |
| `setup` | `--no-preview` | off | Skip full-screen `waysaver show` preview option |

Options after `--` in `waysaver daemon` are validated immediately at startup.

</details>

### Run at login (systemd)

`./packaging/install.sh` and `waysaver setup` handle this automatically. If you used `cargo install`:

```sh
mkdir -p ~/.config/systemd/user
cp packaging/waysaver.service ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable --now waysaver.service
```

`waysaver daemon` automatically reloads `timeout` when `config.toml` changes (style changes apply on the next `waysaver show`). Only run `systemctl --user restart waysaver.service` if you pass `--timeout` explicitly or upgrade the binary.

## Locking

`waysaver` only draws the screensaver. To lock your session too, set your desktop's lock timer longer than `--timeout` (e.g. KDE: System Settings → Screen Locking), or trigger `loginctl lock-session` separately.

## Compatibility

Requires both `wlr-layer-shell` and `ext-idle-notify-v1`:

| Compositor | Status |
|---|---|
| KDE Plasma 6 (KWin) | **Supported** — tested on KDE Plasma 6 (Wayland). |
| Sway | Tested (headless) during development. |
| Hyprland, river, niri, labwc | Expected to work (both protocols are supported). |
| GNOME (Mutter) | **Unsupported** — Mutter lacks `wlr-layer-shell`. |

## Roadmap

- [x] Config file (`~/.config/waysaver/config.toml`) and annotated template
- [x] Automated Linux release tarballs (GitHub Releases) and installer script
- [x] Localised weekday/month names (`LC_TIME` for 14 languages)
- [x] Four clock faces (`seven-seg`, `minimal`, `analog`, `flip`) and `flip` seconds card
- [x] Smooth fade-in, continuous OLED drift, brightness & night-time dimming, battery line
- [x] Interactive setup wizard (`waysaver setup` / `configure`) with live Kitty PNG & Braille preview
- [x] `wp-fractional-scale-v1` + `wp-viewporter` support
- [x] Ready for `crates.io` publishing (`Cargo.toml` metadata and trimmed package)
- [ ] Verify multi-monitor & fractional scaling across KDE Plasma 6 and other compositors

## License

Code: [MIT](LICENSE) © 2026 Harsh Sharma. Issues and PRs welcome — especially compositor reports.
Bundled font (`JetBrains Mono NL Light`): © 2020 The JetBrains Mono Project Authors, [SIL Open Font License 1.1](assets/fonts/OFL.txt).
