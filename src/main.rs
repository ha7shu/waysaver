//! waysaver: a small, native Wayland screensaver and clock.
//!
//! Subcommands:
//!   * `show`    – display the screensaver now (exits on any input)
//!   * `daemon`  – wait for the user to go idle, then run `show`
//!   * `preview` – render one frame to a PNG (no Wayland needed; handy for development)

mod clock;
mod idle;
mod saver;
mod text;

use std::{path::PathBuf, time::Duration};

use anyhow::{Context, Result};
use chrono::{DateTime, Local};
use clap::{Args, Parser, Subcommand};
use tiny_skia::Pixmap;

use clock::{ClockStyle, SecondsStyle};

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
        /// Seconds of inactivity before the screensaver starts.
        #[arg(short, long, default_value_t = 300)]
        timeout: u64,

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

#[derive(Args, Clone)]
struct StyleArgs {
    /// Colour: amber, green, ice, rose, violet, white, or #rrggbb.
    #[arg(long, default_value = "amber", value_parser = clock::parse_color)]
    color: [u8; 3],

    /// Background colour (black is best for OLED screens).
    #[arg(long, default_value = "#000000", value_parser = clock::parse_color)]
    background: [u8; 3],

    /// How to show seconds.
    #[arg(long, value_enum, default_value_t = SecondsStyle::Bar)]
    seconds: SecondsStyle,

    /// Use a 12-hour clock with an AM/PM label.
    #[arg(long)]
    twelve_hour: bool,

    /// Hide the date line.
    #[arg(long)]
    no_date: bool,

    /// Date line format (strftime). It is shown in upper case.
    #[arg(long, default_value = clock::DEFAULT_DATE_FORMAT, value_parser = clock::validate_date_format)]
    date_format: String,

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

impl From<StyleArgs> for ClockStyle {
    fn from(a: StyleArgs) -> Self {
        ClockStyle {
            color: a.color,
            background: a.background,
            seconds: a.seconds,
            twelve_hour: a.twelve_hour,
            drift: !a.no_drift,
            glow: !a.no_glow,
            slant: !a.no_slant,
            pulse_colon: !a.steady_colon,
            date_format: (!a.no_date).then_some(a.date_format),
        }
    }
}

fn validate_show_args(show_args: &[String]) -> Result<()> {
    let args = ["waysaver", "show"].into_iter().chain(show_args.iter().map(String::as_str));
    Cli::try_parse_from(args).map_err(|e| anyhow::anyhow!("invalid options for `show`:\n{e}"))?;
    Ok(())
}

fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Show(style) => saver::run(style.into()),
        Command::Daemon { timeout, show_args } => {
            validate_show_args(&show_args)?;
            idle::run(Duration::from_secs(timeout), show_args)
        }
        Command::Preview { out, width, height, at, style } => {
            let mut pixmap = Pixmap::new(width, height).context("invalid preview size")?;
            clock::render(&mut pixmap, at.unwrap_or_else(Local::now), &style.into());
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
}
