# Changelog

All notable changes are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/).

## [Unreleased]

## [1.0.1] - 2026-12-25

### Added
- External idle-inhibitor detection in `waysaver daemon` (`src/inhibit.rs`): checks
  `org.freedesktop.PowerManagement.Inhibit`, `org.freedesktop.login1` `idle`/`block`
  inhibitors, MPRIS2 `PlaybackStatus = "Playing"` players (browsers, video players,
  etc.), and active unmuted non-event audio playback/capture streams via `pactl`
  (calls, recording, games, web video without MPRIS), using `--timeout=2` on `busctl`
  calls so hung services cannot stall the daemon. Configurable via `inhibit_media` /
  `inhibit_audio` and `--no-inhibit-media` / `--no-inhibit-audio` (reloaded live).

### Changed
- Switched OLED drift from continuous subpixel crawling to **fade-relocate drift** across
  all four clock faces (`saver.rs`, `clock.rs`): holds each whole-pixel offset steady
  for 3 minutes, then fades out (650 ms), shifts invisibly at zero opacity, and fades
  back in (650 ms), eliminating `tiny-skia` 4×4 anti-aliasing shimmer and stepping.

### Fixed
- Replaced `tiny_skia::Pixmap::draw_pixmap` (`anti_alias: false` internally) with an
  anti-aliased bilinear `fill_rect` blit (`draw_pixmap_aa`) in `clock.rs` so split-flap
  card borders never snap by whole pixels during fractional transforms.

## [1.0.0] - 2026-12-25

### Added
- Built-in theme presets (`--theme` / `theme`): `retro-amber`, `braun`, `airport`,
  `minimal-ice`, `phosphor`, and `nightstand` (`theme < config < CLI` precedence).
- Night colour override (`--night-color` / `night_color`) applied during `night_hours`.
- Subtle OLED-safe twinkling starfield ambient mode (`--ambient stars` / `ambient = "stars"`).
- Inline seconds card beside minutes in `flip` mode (`--flip-seconds-inline` /
  `flip_seconds_inline = true`).
- Configurable OLED drift amplitude (`--drift-amount` / `drift_amount`, `0.0`–`0.10`) and
  label text scale (`--scale` / `scale`, `0.6`–`1.6`).
- Session countdown timer mode (`--timer <duration>`, e.g. `25m`, `1h30m`, `05:30`,
  pulsing `TIMER DONE` at zero).
- Live `config.toml` reload in `waysaver daemon` using `calloop` (polls mtime every 2 s
  when `--timeout` is not locked on the CLI).
- Battery-aware frame pacing in `saver.rs`: drops continuous 30 fps animations to 1 Hz
  while discharging on battery (keeping 60 fps fade/flip transitions and `TIMER DONE` pulse).
- Updated `waysaver setup` with a theme preset step, inline flip-seconds choice, ambient
  starfield toggle, night colour tint toggle, and `"Keep current (...)"` preset rows so
  custom values advance cleanly on `Enter`.

### Fixed
- Attached `wp-fractional-scale-v1` and `wp-viewporter` before the initial surface
  commit in `saver.rs` so compositors can deliver `preferred_scale` with the first
  `configure` event.
- Prevented `saver.rs` from spinning at 60 fps for fade-in before any surface is configured.
- Tracked `timer_remaining` in `saver.rs::update_flips` so `flip` countdown timers animate
  from the previous remaining value instead of wall-clock time.
- Included `hour_flip` in `waysaver preview --flip-progress` when `minute == 0`.
- Updated `packaging/install.sh` to always rebuild from source in repo checkouts, overwrite
  any existing `~/.cargo/bin/waysaver`, warn on other shadowing `PATH` binaries, and note
  separate Cargo installs during `--uninstall`.

### Changed
- Upgraded `FlipCardCache` to `RenderCache` in `clock.rs`, caching up to 12 flip cards
  (zero-clone lookup, reusable scratch buffer) and 2 seven-segment path sizes (avoiding
  thrashing between main and seconds digits).
- Replaced `Vec` allocation with scalar accumulation in `battery.rs`.
- Deduplicated row-shading logic (`shade_rows`), frame setup (`prepare_frame`), and
  grouped card/hand parameter structs in `clock.rs`.
- Added `documentation` metadata and trimmed `Cargo.toml` `exclude` list for clean
  `crates.io` packaging.
- Removed AUR / `.deb` / `.rpm` packaging from the `README.md` roadmap, beautified and
  decluttered `README.md`, and aligned OLED drift descriptions with the continuous drift
  behavior introduced in `v0.4.0`.

## [0.4.0] - 2026-12-24

### Added
- Interactive setup wizard (`waysaver setup`, alias `configure`) with zero new
  dependencies, live preview (inline Kitty PNG graphics on Konsole/Kitty/Ghostty/WezTerm,
  2×4 Unicode Braille fallback elsewhere), preview caching, config backup (`.bak`),
  full-screen `waysaver show` preview option, and optional `systemd` user service setup.
- Two new vector clock faces: `analog` (minimal watch dial with 60 ticks, smooth hands,
  sweep second hand or numeric seconds, and center cap) and `flip` (split-flap cards with
  upper/lower flap shading, center hinge line, pins, and optional seconds card).
- Optional `wp-fractional-scale-v1` + `wp-viewporter` support in `saver.rs` for crisp
  rendering on fractional display scales (e.g. 125%, 150%, 175%), falling back to integer
  `wl_surface::set_buffer_scale` on compositors without both protocols.
- Added `analog` and `flip` screenshots to `docs/screenshots/` and `README.md`.
- Added `--seconds flip` (`seconds = "flip"`), a miniature animated split-flap seconds card
  available across all four clock faces.
- Added `--flip-progress <0.0..1.0>` to `waysaver preview` for inspecting mid-flip frames.

### Fixed
- Centered all clock faces at launch: `waysaver preview` and the opening frame of
  `waysaver show` now start at exact drift offset `(0, 0)` instead of jumping off-center
  based on the current wall-clock minute (`drift` now glides smoothly in a continuous
  Lissajous curve around center over time).
- Rebuilt `flip` card rendering using isolated top/bottom card halves with a real physical
  hinge gap, shadow casting, tilt darkening, and 60 fps split-flap animation instead of
  stacking a second rounded rectangle over the card.

### Changed
- Upgraded animations across all faces: 550 ms ease-out fade-in, continuous mechanical
  sweep second hand on `analog`, gliding sub-second progress bar on `bar`, smooth
  raised-cosine breathing colon on `seven-seg`/`minimal`, and smart 60/30/1 Hz frame pacing.
- Refreshed centered `README.md` screenshots (`amber`, `ice-12h`, `rose-digits`,
  `white-minimal`).
- Interactive `waysaver setup` launch at the end of `packaging/install.sh` when running in
  a terminal (`--no-setup` to skip).

### Changed
- Avoided per-frame battery string cloning and bit-shift RGBA→ARGB8888 conversion in
  `saver.rs` on little-endian systems.
- Updated `setup.rs` to filter colon/glow/slant effect toggles to matching clock faces and
  cleaned up repeated wizard boilerplate.

## [0.3.0] - 2026-12-24

### Added
- Brightness multiplier (`--brightness`) and automatic night-time dimming (`--night-dim`,
  `--night-hours`, default `22:00-07:00`), blending cleanly toward the background colour.
- `minimal` text clock face (`--face minimal`) using the embedded `JetBrains Mono NL Light`.
- Smooth 350 ms cubic ease-out fade-in when `waysaver show` opens (`--no-fade` to disable).
- Optional laptop battery line (`--show-battery` / `battery = true`), reading
  `/sys/class/power_supply` directly and skipping peripheral `Device`-scoped batteries.
- Localised weekday/month names via `LC_ALL` / `LC_TIME` / `LANG` for 14 languages
  (`de`, `fr`, `es`, `it`, `pt`, `nl`, `pl`, `sv`, `da`, `no`/`nb`, `fi`, `tr`, `ru`, `uk`),
  with a unit test verifying glyph coverage in the embedded font.

### Fixed
- Ignore tiny pointer jitter (`< 10 px` from entry/grace anchor) so desk vibrations or
  optical mouse drift don't accidentally dismiss `waysaver show`.
- Check `child.try_wait()` before sending `kill()` in `idle.rs` and fall back to the
  un-deleted executable path / `PATH` if the binary is replaced while the daemon runs.

### Changed
- Replaced bundled `Poppins Light` with `JetBrains Mono NL Light` (SIL OFL 1.1) for a
  crisper instrument-style date line and AM/PM label; refreshed README screenshots.
- Removed `CONTRIBUTING.md` and `.github/ISSUE_TEMPLATE/`, lightly trimmed `README.md`
  and `packaging/install.sh`.

## [0.2.0] - 2026-12-24

### Added
- Optional flat TOML config file (`~/.config/waysaver/config.toml`) with zero new
  dependencies; CLI flags override config values.
- Annotated example config (`packaging/config.example.toml`).
- Installer / uninstaller script (`packaging/install.sh`) supporting release tarballs and
  source builds, setting up `~/.local/bin/waysaver`, default config, and systemd user unit.
- Automated GitHub Releases workflow (`.github/workflows/release.yml`) for Linux `x86_64`
  and `aarch64` tarballs with `SHA256SUMS`.

### Changed
- Dimmed unlit seven-segment ghost lines (`alpha` 14 → 5), the seconds bar track (28 → 18),
  and the off-state pulsing colon (70 → 45), and refreshed the README screenshots.
- Updated `packaging/waysaver.service` to read defaults from `config.toml` instead of
  hardcoding `--timeout 300`.
- Marked KDE Plasma 6 (KWin) as tested on real hardware in the README compatibility table.

## [0.1.0] - 2026-12-24

### Added
- Fullscreen `wlr-layer-shell` clock (`show`), idle daemon via `ext-idle-notify-v1`
  (`daemon`), and PNG `preview` with `--at 'YYYY-MM-DD HH:MM:SS'`.
- Seven-segment vector clock face with soft glow (`--no-glow`), slight slant (`--no-slant`),
  pulsing colon (`--steady-colon`), slow OLED drift (`--no-drift`), and 12-hour mode with
  AM/PM label (`--twelve-hour`).
- Seconds progress bar (default) or digits (`--seconds bar|digits|off`).
- Date line set in an embedded font (Poppins Light, SIL OFL 1.1) with wide letter-spacing
  (`--date-format` / `--no-date`), skipping blank formatted output.
- Named colours (`amber`, `green`, `ice`, `rose`, `violet`, `white`), strict hex `#rrggbb`,
  and `--background`.
- Startup validation for options forwarded after `waysaver daemon -- ...`.
- Multi-monitor and multi-seat support with keyboard, pointer, and touch dismissal,
  per-surface buffer reuse, overflow-safe shm sizing, and native-endian `Argb8888` pixel
  packing.
- `systemd` user unit (`packaging/waysaver.service`), GitHub Actions CI workflow, and
  compatibility report issue template.

[Unreleased]: https://github.com/ha7shu/waysaver/compare/v1.0.1...HEAD
[1.0.1]: https://github.com/ha7shu/waysaver/compare/v1.0.0...v1.0.1
[1.0.0]: https://github.com/ha7shu/waysaver/compare/v0.4.0...v1.0.0
[0.4.0]: https://github.com/ha7shu/waysaver/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/ha7shu/waysaver/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/ha7shu/waysaver/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/ha7shu/waysaver/releases/tag/v0.1.0
