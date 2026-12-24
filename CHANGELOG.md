# Changelog

All notable changes are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/).

## [Unreleased]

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

[Unreleased]: https://github.com/ha7shu/waysaver/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/ha7shu/waysaver/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/ha7shu/waysaver/releases/tag/v0.1.0
