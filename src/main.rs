//! waysaver: a small, native Wayland screensaver and clock.
//!
//! Subcommands:
//!   * `show`    – display the screensaver now (exits on any input)
//!   * `daemon`  – wait for the user to go idle, then run `show`
//!   * `preview` – render one frame to a PNG (no Wayland needed; handy for development)

mod clock;
mod config;
mod idle;
mod saver;
mod text;

use std::{path::PathBuf, time::Duration};

use anyhow::{Context, Result};
use chrono::{DateTime, Local};
use clap::{Args, Parser, Subcommand};
use tiny_skia::Pixmap;

use clock::{ClockStyle, SecondsStyle};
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
        #[command(flatten)]
        style: StyleArgs,
    },
}

#[derive(Args, Clone, Default)]
struct StyleArgs {
    /// Colour: amber, green, ice, rose, violet, white, or #rrggbb.
    #[arg(long, value_parser = clock::parse_color)]
    color: Option<[u8; 3]>,

    /// Background colour (black is best for OLED screens).
    #[arg(long, value_parser = clock::parse_color)]
    background: Option<[u8; 3]>,

    /// How to show seconds.
    #[arg(long, value_enum)]
    seconds: Option<SecondsStyle>,

    /// Use a 12-hour clock with an AM/PM label.
    #[arg(long)]
    twelve_hour: bool,

    /// Hide the date line.
    #[arg(long)]
    no_date: bool,

    /// Date line format (strftime). It is shown in upper case.
    #[arg(long, value_parser = clock::validate_date_format)]
    date_format: Option<String>,

    /// Keep the clock fixed instead of slowly drifting (drifting reduces OLED burn-in).
    #[arg(long)]
    no_drift: bool,

    /// Turn off the soft glow around the digits.
    #[arg(long)]
    no_glow: bool,

    /// Draw upright digits instead of slightly slanted ones.
    #[arg(long)]
    no_slant: bool,

    /// Keep the colon lit instead of pulsing it every second.
    #[arg(long)]
    steady_colon: bool,
}

impl StyleArgs {
    /// Merge CLI overrides on top of `cfg` and built-in defaults.
    fn resolve(self, cfg: &Config) -> ClockStyle {
        let defaults = ClockStyle::default();
        let show_date = !self.no_date && cfg.date.unwrap_or(true);
        let fmt = self.date_format.or_else(|| cfg.date_format.clone()).or(defaults.date_format);
        ClockStyle {
            color: self.color.or(cfg.color).unwrap_or(defaults.color),
            background: self.background.or(cfg.background).unwrap_or(defaults.background),
            seconds: self.seconds.or(cfg.seconds).unwrap_or(defaults.seconds),
            twelve_hour: self.twelve_hour || cfg.twelve_hour.unwrap_or(defaults.twelve_hour),
            drift: !self.no_drift && cfg.drift.unwrap_or(defaults.drift),
            glow: !self.no_glow && cfg.glow.unwrap_or(defaults.glow),
            slant: !self.no_slant && cfg.slant.unwrap_or(defaults.slant),
            pulse_colon: !self.steady_colon && cfg.pulse_colon.unwrap_or(defaults.pulse_colon),
            date_format: if show_date { fmt } else { None },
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
    let cfg = config::load_default()?;
    match cli.command {
        Command::Show(style) => saver::run(style.resolve(&cfg)),
        Command::Daemon { timeout, show_args } => {
            validate_show_args(&show_args)?;
            let timeout_secs = timeout.or(cfg.timeout).unwrap_or(300);
            idle::run(Duration::from_secs(timeout_secs), show_args)
        }
        Command::Preview { out, width, height, at, style } => {
            let mut pixmap = Pixmap::new(width, height).context("invalid preview size")?;
            clock::render(&mut pixmap, at.unwrap_or_else(Local::now), &style.resolve(&cfg));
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
