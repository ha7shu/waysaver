# Contributing to waysaver

Thanks for helping! The most valuable contributions right now are **compatibility
reports**: run `waysaver show` and `waysaver daemon` on your compositor and tell us
what happened (use the "Compatibility report" issue template).

## Development setup

```sh
git clone https://github.com/ha7shu/waysaver.git && cd waysaver
cargo run -- preview --out /tmp/p.png      # iterate on the look without Wayland
cargo run -- show                          # needs a Wayland session
```

Useful for the clock face: `preview --at '2026-12-24 21:47:18'` renders a fixed time.

To test the Wayland parts without disturbing your desktop, run a nested or headless
compositor, e.g. `WLR_BACKENDS=headless WLR_RENDERER=pixman sway` and point
`WAYLAND_DISPLAY` at it. `grim` takes screenshots there and `wtype` can send key presses.

## Before opening a PR

```sh
cargo fmt --all
cargo clippy --all-targets -- -D warnings
cargo test
```

Keep `src/clock.rs` and `src/text.rs` free of Wayland code so they stay testable.
Add a line to `CHANGELOG.md` under *Unreleased*.

## Licensing

Code is MIT. Contributions are accepted under the same licence. The bundled font
(Poppins) is under the SIL Open Font License; see `assets/fonts/OFL.txt`.
