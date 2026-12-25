//! waysaver: a small, native Wayland screensaver and clock.
//!
//! Subcommands:
//!   * `show`    – display the screensaver now (exits on any input)
//!   * `daemon`  – wait for the user to go idle, then run `show`
//!   * `setup`   – interactive wizard to configure waysaver and its systemd service
//!   * `preview` – render one frame to a PNG (no Wayland needed; handy for development)

mod battery;
mod clock;
mod config;
mod idle;
mod inhibit;
mod locale;
mod saver;
mod setup;
mod text;

use std::path::PathBuf;

use anyhow::{Context, Result};
use chrono::{DateTime, Local};
use clap::{Args, Parser, Subcommand};
use tiny_skia::Pixmap;

use clock::{AmbientMode, ClockFace, ClockStyle, NightHours, SecondsStyle, Theme};
use config::Config;

#[derive(Parser)]
#[command(version, about, long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show the screensaver now. Any key press or mouse activity closes it.
    Show(StyleArgs),

    /// Run in the background and start the screensaver after the system goes idle.
    Daemon {
        /// Seconds of inactivity before the screensaver starts (default: 300 or config.toml).
        #[arg(short, long)]
        timeout: Option<u64>,

        /// Do not inhibit while MPRIS2 media players (e.g. VLC, browsers) report Playing.
        #[arg(long)]
        no_inhibit_media: bool,

        /// Do not inhibit while unmuted non-event audio streams are active.
        #[arg(long)]
        no_inhibit_audio: bool,

        /// Options forwarded to `show`, e.g. `waysaver daemon -- --color ice`.
        #[arg(last = true)]
        show_args: Vec<String>,
    },

    /// Render a single frame to a PNG file (no Wayland required).
    Preview {
        /// Output file.
        #[arg(short, long, default_value = "preview.png")]
        out: PathBuf,
        #[arg(long, default_value_t = 1920)]
        width: u32,
        #[arg(long, default_value_t = 1080)]
        height: u32,
        /// Render this local time instead of now, as 'YYYY-MM-DD HH:MM:SS'.
        #[arg(long, value_parser = clock::parse_local_datetime)]
        at: Option<DateTime<Local>>,
        /// Render a mid-flip preview frame (`0.0` to `1.0`) for flip cards.
        #[arg(long, value_parser = clock::parse_unit_float)]
        flip_progress: Option<f32>,
        #[command(flatten)]
        style: StyleArgs,
    },

    /// Interactive setup wizard with live clock preview (alias: `configure`).
    #[command(visible_alias = "configure")]
    Setup {
        /// Write configuration to this path instead of ~/.config/waysaver/config.toml.
        #[arg(long)]
        config: Option<PathBuf>,

        /// Skip offering to install, enable, or restart the systemd user service.
        #[arg(long)]
        no_systemd: bool,

        /// Skip offering a full-screen `waysaver show` preview before saving.
        #[arg(long)]
        no_preview: bool,
    },
}

#[derive(Args, Clone, Default)]
struct StyleArgs {
    /// Built-in theme preset (overridden by explicit config or CLI options).
    #[arg(long, value_enum)]
    theme: Option<Theme>,

    /// Clock face style.
    #[arg(long, value_enum)]
    face: Option<ClockFace>,

    /// Colour: amber, green, ice, rose, violet, white, or #rrggbb.
    #[arg(long, value_parser = clock::parse_color)]
    color: Option<[u8; 3]>,

    /// Background colour (black is best for OLED screens).
    #[arg(long, value_parser = clock::parse_color)]
    background: Option<[u8; 3]>,

    /// Overall brightness multiplier (0.05 to 1.0).
    #[arg(long, value_parser = clock::parse_brightness)]
    brightness: Option<f32>,

    /// Extra brightness multiplier applied during --night-hours (0.05 to 1.0).
    #[arg(long, value_parser = clock::parse_brightness)]
    night_dim: Option<f32>,

    /// Accent colour override applied during --night-hours (e.g. #ff3b30).
    #[arg(long, value_parser = clock::parse_color)]
    night_color: Option<[u8; 3]>,

    /// Local time window for --night-dim / --night-color, as HH:MM-HH:MM.
    #[arg(long, value_parser = clock::parse_night_hours)]
    night_hours: Option<NightHours>,

    /// Subtle OLED-safe background ambient effect.
    #[arg(long, value_enum)]
    ambient: Option<AmbientMode>,

    /// How to show seconds.
    #[arg(long, value_enum)]
    seconds: Option<SecondsStyle>,

    /// In `flip` mode with `--seconds flip`, place the seconds card beside minutes.
    #[arg(long)]
    flip_seconds_inline: bool,

    /// Use a 12-hour clock with an AM/PM label.
    #[arg(long)]
    twelve_hour: bool,

    /// Hide the date line.
    #[arg(long)]
    no_date: bool,

    /// Date line format (strftime). It is shown in upper case.
    #[arg(long, value_parser = clock::validate_date_format)]
    date_format: Option<String>,

    /// Show laptop battery percentage below the date (ignored on desktops).
    #[arg(long)]
    show_battery: bool,

    /// Keep the clock fixed instead of slowly drifting (drifting reduces OLED burn-in).
    #[arg(long)]
    no_drift: bool,

    /// Maximum drift amplitude as a fraction of screen dimensions (0.0 to 0.10).
    #[arg(long, value_parser = clock::parse_drift_amount)]
    drift_amount: Option<f32>,

    /// Text size multiplier for date, battery, and AM/PM labels (0.6 to 1.6).
    #[arg(long, value_parser = clock::parse_scale)]
    scale: Option<f32>,

    /// Turn off the soft glow around the digits (`seven-seg` face).
    #[arg(long)]
    no_glow: bool,

    /// Draw upright digits instead of slightly slanted ones (`seven-seg` face).
    #[arg(long)]
    no_slant: bool,

    /// Keep the colon lit instead of pulsing it every second.
    #[arg(long)]
    steady_colon: bool,

    /// Disable the smooth fade-in when `waysaver show` opens.
    #[arg(long)]
    no_fade: bool,

    /// Show a countdown timer instead of the wall clock (e.g. `25m`, `1h30m`, `05:30`).
    #[arg(long, value_parser = clock::parse_duration)]
    timer: Option<u64>,
}

impl StyleArgs {
    /// Merge `theme < config < CLI` overrides on top of built-in defaults.
    fn resolve(self, cfg: &Config) -> ClockStyle {
        let mut base = ClockStyle::default();
        if let Some(theme) = self.theme.or(cfg.theme) {
            theme.apply(&mut base);
        }
        let show_date = !self.no_date && cfg.date.unwrap_or(true);
        let fmt = self.date_format.or_else(|| cfg.date_format.clone()).or(base.date_format);
        ClockStyle {
            face: self.face.or(cfg.face).unwrap_or(base.face),
            color: self.color.or(cfg.color).unwrap_or(base.color),
            background: self.background.or(cfg.background).unwrap_or(base.background),
            brightness: self.brightness.or(cfg.brightness).unwrap_or(base.brightness),
            night_dim: self.night_dim.or(cfg.night_dim).or(base.night_dim),
            night_color: self.night_color.or(cfg.night_color).or(base.night_color),
            night_hours: self.night_hours.or(cfg.night_hours).unwrap_or(base.night_hours),
            ambient: self.ambient.or(cfg.ambient).unwrap_or(base.ambient),
            seconds: self.seconds.or(cfg.seconds).unwrap_or(base.seconds),
            flip_seconds_inline: self.flip_seconds_inline
                || cfg.flip_seconds_inline.unwrap_or(base.flip_seconds_inline),
            twelve_hour: self.twelve_hour || cfg.twelve_hour.unwrap_or(base.twelve_hour),
            drift: !self.no_drift && cfg.drift.unwrap_or(base.drift),
            drift_amount: self.drift_amount.or(cfg.drift_amount).unwrap_or(base.drift_amount),
            scale: self.scale.or(cfg.scale).unwrap_or(base.scale),
            glow: !self.no_glow && cfg.glow.unwrap_or(base.glow),
            slant: !self.no_slant && cfg.slant.unwrap_or(base.slant),
            pulse_colon: !self.steady_colon && cfg.pulse_colon.unwrap_or(base.pulse_colon),
            fade: !self.no_fade && cfg.fade.unwrap_or(base.fade),
            show_battery: self.show_battery || cfg.battery.unwrap_or(base.show_battery),
            date_format: if show_date { fmt } else { None },
            lang: base.lang,
            timer_secs: self.timer,
        }
    }
}

fn validate_show_args(show_args: &[String]) -> Result<()> {
    let args = ["waysaver", "show"].into_iter().chain(show_args.iter().map(String::as_str));
    Cli::try_parse_from(args).map_err(|e| anyhow::anyhow!("invalid options for `show`:\n{e}"))?;
    Ok(())
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Command::Setup { config, no_systemd, no_preview } => setup::run(setup::SetupOptions {
            config_path: config,
            setup_systemd: !no_systemd,
            allow_preview: !no_preview,
        }),
        Command::Show(style) => {
            let cfg = config::load_default()?;
            saver::run(style.resolve(&cfg))
        }
        Command::Daemon { timeout, no_inhibit_media, no_inhibit_audio, show_args } => {
            let cfg = config::load_default()?;
            validate_show_args(&show_args)?;
            let timeout_secs = timeout.or(cfg.timeout).unwrap_or(300);
            let cli_media = no_inhibit_media.then_some(false);
            let cli_audio = no_inhibit_audio.then_some(false);
            let inhibit_opts = inhibit::InhibitOptions {
                media: cli_media.or(cfg.inhibit_media).unwrap_or(true),
                audio: cli_audio.or(cfg.inhibit_audio).unwrap_or(true),
            };
            idle::run(timeout, timeout_secs, cli_media, cli_audio, inhibit_opts, show_args)
        }
        Command::Preview { out, width, height, at, flip_progress, style } => {
            let cfg = config::load_default()?;
            let mut pixmap = Pixmap::new(width, height).context("invalid preview size")?;
            let resolved = style.resolve(&cfg);
            let when = at.unwrap_or_else(Local::now);
            let bat = resolved.show_battery.then(battery::read).flatten().map(|b| b.label());
            let mut rs = clock::RenderState::steady(when, 1.0);
            if let Some(p) = flip_progress {
                if chrono::Timelike::minute(&when) == 0 {
                    let prev_h = if resolved.twelve_hour {
                        match (chrono::Timelike::hour(&when) + 23) % 12 {
                            0 => 12,
                            x => x,
                        }
                    } else {
                        (chrono::Timelike::hour(&when) + 23) % 24
                    };
                    rs.hour_flip = Some(clock::FlipTransition { from: prev_h, progress: p });
                }
                let prev_m = (chrono::Timelike::minute(&when) + 59) % 60;
                let prev_s = (chrono::Timelike::second(&when) + 59) % 60;
                rs.minute_flip = Some(clock::FlipTransition { from: prev_m, progress: p });
                rs.second_flip = Some(clock::FlipTransition { from: prev_s, progress: p });
            }
            clock::render_frame_animated(&mut pixmap, when, &resolved, &rs, bat.as_deref());
            pixmap.save_png(&out).with_context(|| format!("writing {}", out.display()))?;
            println!("wrote {}", out.display());
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_forwarded_show_args() {
        let to_vec = |xs: &[&str]| xs.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(validate_show_args(&to_vec(&[])).is_ok());
        assert!(validate_show_args(&to_vec(&["--color", "ice", "--twelve-hour"])).is_ok());
        assert!(validate_show_args(&to_vec(&["--colour", "ice"])).is_err());
        assert!(validate_show_args(&to_vec(&["--color", "bogus"])).is_err());
        assert!(validate_show_args(&to_vec(&["--date-format", "%Q"])).is_err());
        assert!(validate_show_args(&to_vec(&["--help"])).is_err());
        assert!(validate_show_args(&to_vec(&["unexpected"])).is_err());
    }

    #[test]
    fn cli_overrides_config_values() {
        let cfg = Config {
            color: Some([0x7d, 0xd3, 0xfc]),
            seconds: Some(SecondsStyle::Digits),
            drift: Some(false),
            glow: Some(true),
            date: Some(true),
            date_format: Some("%Y-%m-%d".to_string()),
            ..Config::default()
        };
        let args = StyleArgs {
            color: Some([0xff, 0x6b, 0x8b]),
            no_glow: true,
            no_date: true,
            ..StyleArgs::default()
        };
        let style = args.resolve(&cfg);
        assert_eq!(style.color, [0xff, 0x6b, 0x8b]);
        assert_eq!(style.seconds, SecondsStyle::Digits);
        assert!(!style.drift);
        assert!(!style.glow);
        assert_eq!(style.date_format, None);
    }
}
