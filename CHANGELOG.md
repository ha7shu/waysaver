# Changelog

All notable changes are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/).

## [Unreleased]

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

[Unreleased]: https://github.com/ha7shu/waysaver/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/ha7shu/waysaver/releases/tag/v0.1.0
