//! Interactive terminal setup wizard (`waysaver setup` / `waysaver configure`).
//!
//! Zero external crates and zero `unsafe`: uses `stty` for raw single-key input
//! (always restored via [`Drop`]), ANSI escape sequences with automatic color
//! capability fallback, and `tiny-skia` half-block rendering powered directly
//! by [`clock::render_frame`] so every choice updates a live preview in place.

use std::{
    env,
    fmt::Write as _,
    fs,
    io::{self, IsTerminal, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Local, TimeZone};
use tiny_skia::Pixmap;

use crate::{
    battery,
    clock::{self, ClockFace, ClockStyle, NightHours, SecondsStyle},
    config::{self, Config},
    locale, saver,
};

const DEFAULT_TIMEOUT: u64 = 300;
const SAMPLE_DATE: (i32, u32, u32) = (2026, 12, 24);
const SAMPLE_HOUR: u32 = 21;
const SAMPLE_MIN: u32 = 47;
const SAMPLE_SEC_EVEN: u32 = 42;
const SAMPLE_SEC_ODD: u32 = 43;
const SAMPLE_BATTERY_LABEL: &str = "82% · CHARGING";

/// Options passed from the `waysaver setup` CLI subcommand.
pub struct SetupOptions {
    pub config_path: Option<PathBuf>,
    pub setup_systemd: bool,
    pub allow_preview: bool,
}

/// Complete resolved settings edited inside the wizard.
#[derive(Clone, Debug, PartialEq)]
struct WizardState {
    timeout: u64,
    face: ClockFace,
    color: [u8; 3],
    background: [u8; 3],
    brightness: f32,
    night_dim: Option<f32>,
    night_hours: NightHours,
    seconds: SecondsStyle,
    twelve_hour: bool,
    date: bool,
    date_format: String,
    battery: bool,
    drift: bool,
    glow: bool,
    slant: bool,
    pulse_colon: bool,
    fade: bool,
}

impl WizardState {
    fn from_config(cfg: &Config) -> Self {
        let d = ClockStyle::default();
        Self {
            timeout: cfg.timeout.unwrap_or(DEFAULT_TIMEOUT),
            face: cfg.face.unwrap_or(d.face),
            color: cfg.color.unwrap_or(d.color),
            background: cfg.background.unwrap_or(d.background),
            brightness: cfg.brightness.unwrap_or(d.brightness),
            night_dim: cfg.night_dim,
            night_hours: cfg.night_hours.unwrap_or(d.night_hours),
            seconds: cfg.seconds.unwrap_or(d.seconds),
            twelve_hour: cfg.twelve_hour.unwrap_or(d.twelve_hour),
            date: cfg.date.unwrap_or(true),
            date_format: cfg
                .date_format
                .clone()
                .unwrap_or_else(|| clock::DEFAULT_DATE_FORMAT.to_string()),
            battery: cfg.battery.unwrap_or(d.show_battery),
            drift: cfg.drift.unwrap_or(d.drift),
            glow: cfg.glow.unwrap_or(d.glow),
            slant: cfg.slant.unwrap_or(d.slant),
            pulse_colon: cfg.pulse_colon.unwrap_or(d.pulse_colon),
            fade: cfg.fade.unwrap_or(d.fade),
        }
    }

    fn to_config(&self) -> Config {
        Config {
            timeout: Some(self.timeout),
            face: Some(self.face),
            color: Some(self.color),
            background: Some(self.background),
            brightness: Some(self.brightness),
            night_dim: self.night_dim,
            night_hours: Some(self.night_hours),
            seconds: Some(self.seconds),
            twelve_hour: Some(self.twelve_hour),
            date: Some(self.date),
            date_format: Some(self.date_format.clone()),
            battery: Some(self.battery),
            drift: Some(self.drift),
            glow: Some(self.glow),
            slant: Some(self.slant),
            pulse_colon: Some(self.pulse_colon),
            fade: Some(self.fade),
        }
    }

    fn to_style(&self, lang: &str) -> ClockStyle {
        ClockStyle {
            face: self.face,
            color: self.color,
            background: self.background,
            brightness: self.brightness,
            night_dim: self.night_dim,
            night_hours: self.night_hours,
            seconds: self.seconds,
            twelve_hour: self.twelve_hour,
            drift: self.drift,
            glow: self.glow,
            slant: self.slant,
            pulse_colon: self.pulse_colon,
            fade: self.fade,
            show_battery: self.battery,
            date_format: if self.date { Some(self.date_format.clone()) } else { None },
            lang: lang.to_string(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Face,
    Color,
    Background,
    TimeFormat,
    Seconds,
    Date,
    Brightness,
    NightDim,
    NightHours,
    Effects,
    Timeout,
    Review,
}

fn active_steps(state: &WizardState) -> Vec<Step> {
    let mut steps = vec![
        Step::Face,
        Step::Color,
        Step::Background,
        Step::TimeFormat,
        Step::Seconds,
        Step::Date,
        Step::Brightness,
        Step::NightDim,
    ];
    if state.night_dim.is_some() {
        steps.push(Step::NightHours);
    }
    steps.push(Step::Effects);
    steps.push(Step::Timeout);
    steps.push(Step::Review);
    steps
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ColorMode {
    TrueColor,
    Ansi256,
    Ansi16,
    Plain,
}

impl ColorMode {
    fn detect() -> Self {
        if env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty()) {
            return Self::Plain;
        }
        let colorterm = env::var("COLORTERM").unwrap_or_default().to_ascii_lowercase();
        if colorterm.contains("truecolor") || colorterm.contains("24bit") {
            return Self::TrueColor;
        }
        let term = env::var("TERM").unwrap_or_default().to_ascii_lowercase();
        if ["kitty", "alacritty", "foot", "ghostty", "wezterm"].iter().any(|t| term.contains(t)) {
            return Self::TrueColor;
        }
        if term.contains("256color") {
            return Self::Ansi256;
        }
        Self::Ansi16
    }

    fn fg(self, rgb: [u8; 3]) -> String {
        match self {
            Self::TrueColor => format!("\x1b[38;2;{};{};{}m", rgb[0], rgb[1], rgb[2]),
            Self::Ansi256 => format!("\x1b[38;5;{}m", rgb_to_ansi256(rgb)),
            Self::Ansi16 => format!("\x1b[{}m", rgb_to_ansi16(rgb, false)),
            Self::Plain => String::new(),
        }
    }

    fn bg(self, rgb: [u8; 3]) -> String {
        match self {
            Self::TrueColor => format!("\x1b[48;2;{};{};{}m", rgb[0], rgb[1], rgb[2]),
            Self::Ansi256 => format!("\x1b[48;5;{}m", rgb_to_ansi256(rgb)),
            Self::Ansi16 => format!("\x1b[{}m", rgb_to_ansi16(rgb, true)),
            Self::Plain => String::new(),
        }
    }

    fn reset(self) -> &'static str {
        if self == Self::Plain { "" } else { "\x1b[0m" }
    }

    fn bold(self) -> &'static str {
        if self == Self::Plain { "" } else { "\x1b[1m" }
    }

    fn dim(self) -> &'static str {
        if self == Self::Plain { "" } else { "\x1b[2m" }
    }
}

/// Maps an RGB colour to the nearest xterm-256 palette index.
fn rgb_to_ansi256(rgb: [u8; 3]) -> u8 {
    let [r, g, b] = rgb;
    if r == g && g == b {
        if r < 8 {
            return 16;
        }
        if r > 248 {
            return 231;
        }
        return (((r as u16 - 8) * 24) / 247) as u8 + 232;
    }
    let idx = |c: u8| ((c as u16 * 5 + 127) / 255) as u8;
    16 + 36 * idx(r) + 6 * idx(g) + idx(b)
}

fn rgb_to_ansi16(rgb: [u8; 3], is_bg: bool) -> u8 {
    let [r, g, b] = rgb;
    let max = r.max(g).max(b);
    let base = if max < 32 {
        30 // black
    } else if r > 180 && g > 180 && b > 180 {
        37 // white
    } else if r >= g && r >= b && g > 100 && b < 100 {
        33 // yellow / amber
    } else if r >= g && r >= b {
        31 // red / rose
    } else if g >= r && g >= b {
        32 // green
    } else if b >= r && g > 140 {
        36 // cyan / ice
    } else if r > 110 && b > 140 {
        35 // magenta / violet
    } else {
        34 // blue
    };
    if is_bg { base + 10 } else { base }
}

/// Ensure UI accents stay visible even if the user picks a very dark clock colour.
fn ui_accent(rgb: [u8; 3]) -> [u8; 3] {
    let lum = rgb[0] as u16 * 3 + rgb[1] as u16 * 6 + rgb[2] as u16;
    if lum < 450 { [0xff, 0xb0, 0x00] } else { rgb }
}

/// Guard that places the terminal in raw mode on the alternate screen and
/// always restores the previous state on drop.
struct RawTerminal {
    saved_stty: String,
    alt_screen: bool,
}

impl RawTerminal {
    fn enter() -> Result<Self> {
        let out = Command::new("stty")
            .arg("-g")
            .stdin(Stdio::inherit())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
            .context("running `stty -g` to inspect terminal settings")?;
        if !out.status.success() {
            bail!("failed to read terminal settings via `stty`");
        }
        let saved_stty = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if saved_stty.is_empty() {
            bail!("`stty -g` returned empty settings");
        }

        let mut term = Self { saved_stty, alt_screen: false };
        term.apply_raw()?;
        let mut stdout = io::stdout();
        write!(stdout, "\x1b[?1049h\x1b[?25l")?;
        stdout.flush()?;
        term.alt_screen = true;
        Ok(term)
    }

    fn apply_raw(&self) -> Result<()> {
        // `min 0 time 1` (100 ms read timeout) lets us distinguish a lone Esc
        // keypress from escape-prefixed arrow keys without unsafe/libc.
        let status = Command::new("stty")
            .args(["-icanon", "-echo", "-isig", "min", "0", "time", "1"])
            .stdin(Stdio::inherit())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .context("running `stty` to enter raw mode")?;
        if !status.success() {
            bail!("failed to switch terminal to raw mode");
        }
        Ok(())
    }

    fn restore_stty(&self) {
        let _ = Command::new("stty")
            .arg(&self.saved_stty)
            .stdin(Stdio::inherit())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }

    fn size(&self) -> (usize, usize) {
        let out = Command::new("stty")
            .arg("size")
            .stdin(Stdio::inherit())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output();
        if let Ok(out) = out {
            if out.status.success() {
                let text = String::from_utf8_lossy(&out.stdout);
                let mut parts = text.split_whitespace();
                if let (Some(r), Some(c)) = (parts.next(), parts.next()) {
                    if let (Ok(rows), Ok(cols)) = (r.parse::<usize>(), c.parse::<usize>()) {
                        if rows > 0 && cols > 0 {
                            return (rows, cols);
                        }
                    }
                }
            }
        }
        (24, 80)
    }

    fn with_normal_screen<T>(&self, f: impl FnOnce() -> T) -> T {
        let mut stdout = io::stdout();
        let _ = write!(stdout, "\x1b[?25h\x1b[?1049l");
        let _ = stdout.flush();
        self.restore_stty();

        let result = f();

        let _ = self.apply_raw();
        let mut stdout = io::stdout();
        let _ = write!(stdout, "\x1b[?1049h\x1b[?25l");
        let _ = stdout.flush();
        result
    }

    fn prompt_line(&self, prompt: &str, color: ColorMode) -> Result<Option<String>> {
        self.restore_stty();
        let mut stdout = io::stdout();
        write!(stdout, "\n  {}{}{}", color.bold(), prompt, color.reset())?;
        write!(stdout, "\x1b[?25h")?;
        stdout.flush()?;

        let mut line = String::new();
        let read_res = io::stdin().read_line(&mut line);

        let _ = write!(stdout, "\x1b[?25l");
        let _ = stdout.flush();
        let _ = self.apply_raw();

        match read_res {
            Ok(0) => Ok(None),
            Ok(_) => {
                let trimmed = line.trim().to_string();
                if trimmed.is_empty() { Ok(None) } else { Ok(Some(trimmed)) }
            }
            Err(e) => Err(e).context("reading input"),
        }
    }
}

impl Drop for RawTerminal {
    fn drop(&mut self) {
        let mut stdout = io::stdout();
        let _ = write!(stdout, "\x1b[?25h");
        if self.alt_screen {
            let _ = write!(stdout, "\x1b[?1049l");
        }
        let _ = stdout.flush();
        self.restore_stty();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Key {
    Up,
    Down,
    Enter,
    Space,
    Back,
    Restart,
    Quit,
    Digit(usize),
}

fn read_byte() -> io::Result<Option<u8>> {
    let mut buf = [0u8; 1];
    match io::stdin().read(&mut buf) {
        Ok(0) => Ok(None),
        Ok(_) => Ok(Some(buf[0])),
        Err(e) if e.kind() == io::ErrorKind::Interrupted => Ok(None),
        Err(e) => Err(e),
    }
}

fn read_key() -> io::Result<Key> {
    loop {
        let Some(b) = read_byte()? else { continue };
        return Ok(match b {
            0x03 | 0x04 | b'q' | b'Q' => Key::Quit,
            b'\r' | b'\n' => Key::Enter,
            b' ' => Key::Space,
            0x7f | 0x08 | b'b' | b'B' | b'h' => Key::Back,
            b'r' | b'R' => Key::Restart,
            b'k' | b'K' => Key::Up,
            b'j' | b'J' => Key::Down,
            b'1'..=b'9' => Key::Digit((b - b'1') as usize),
            0x1b => match read_byte()? {
                Some(b'[') => match read_byte()? {
                    Some(b'A') => Key::Up,
                    Some(b'B') => Key::Down,
                    Some(b'D') => Key::Back,
                    Some(b'C') => Key::Enter,
                    _ => continue,
                },
                Some(b'O') => match read_byte()? {
                    Some(b'A') => Key::Up,
                    Some(b'B') => Key::Down,
                    Some(b'D') => Key::Back,
                    Some(b'C') => Key::Enter,
                    _ => continue,
                },
                None => Key::Back,
                _ => continue,
            },
            _ => continue,
        });
    }
}

struct SelectOption {
    label: String,
    hint: String,
    swatch: Option<[u8; 3]>,
    badge: Option<&'static str>,
}

impl SelectOption {
    fn new(label: impl Into<String>, hint: impl Into<String>) -> Self {
        Self { label: label.into(), hint: hint.into(), swatch: None, badge: None }
    }

    fn with_swatch(mut self, rgb: [u8; 3]) -> Self {
        self.swatch = Some(rgb);
        self
    }

    fn with_badge(mut self, badge: &'static str) -> Self {
        self.badge = Some(badge);
        self
    }
}

enum SelectOutcome {
    Picked(usize),
    Back,
    Restart,
    Quit,
}

struct WizardCtx {
    term: RawTerminal,
    color: ColorMode,
    lang: String,
    detected_battery: Option<String>,
    config_path: PathBuf,
    config_existed: bool,
    config_warning: Option<String>,
    allow_preview: bool,
    wayland_available: bool,
    notice: Option<String>,
}

struct ScreenMeta<'a> {
    step_num: usize,
    total_steps: usize,
    title: &'a str,
    subtitle: &'a str,
    preview_label: &'a str,
    preview_night: bool,
    preview_odd_second: bool,
    extra_chrome_rows: usize,
}

enum StepResult {
    Next,
    Back,
    Restart,
    Quit,
    Save,
}

/// Entry point for `waysaver setup`.
pub fn run(opts: SetupOptions) -> Result<()> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        bail!("`waysaver setup` requires an interactive terminal (use config.toml or CLI flags)");
    }

    let config_path = opts
        .config_path
        .or_else(config::default_path)
        .context("could not determine config path (set XDG_CONFIG_HOME or HOME)")?;

    let (initial_cfg, config_existed, config_warning) = load_initial_config(&config_path);
    let initial_state = WizardState::from_config(&initial_cfg);
    let mut state = initial_state.clone();

    let ctx_term = RawTerminal::enter()?;
    let mut ctx = WizardCtx {
        term: ctx_term,
        color: ColorMode::detect(),
        lang: locale::system_lang(),
        detected_battery: battery::read().map(|b| b.label()),
        config_path,
        config_existed,
        config_warning,
        allow_preview: opts.allow_preview,
        wayland_available: env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()),
        notice: None,
    };

    let mut step = Step::Face;
    let saved_state = loop {
        let steps = active_steps(&state);
        let idx = steps.iter().position(|&s| s == step).unwrap_or(0);
        let step_num = idx + 1;
        let total = steps.len();

        let res = match step {
            Step::Face => step_face(&mut ctx, &mut state, step_num, total)?,
            Step::Color => step_color(&mut ctx, &mut state, step_num, total)?,
            Step::Background => step_background(&mut ctx, &mut state, step_num, total)?,
            Step::TimeFormat => step_time_format(&mut ctx, &mut state, step_num, total)?,
            Step::Seconds => step_seconds(&mut ctx, &mut state, step_num, total)?,
            Step::Date => step_date(&mut ctx, &mut state, step_num, total)?,
            Step::Brightness => step_brightness(&mut ctx, &mut state, step_num, total)?,
            Step::NightDim => step_night_dim(&mut ctx, &mut state, step_num, total)?,
            Step::NightHours => step_night_hours(&mut ctx, &mut state, step_num, total)?,
            Step::Effects => step_effects(&mut ctx, &mut state, step_num, total)?,
            Step::Timeout => step_timeout(&mut ctx, &mut state, step_num, total)?,
            Step::Review => step_review(&mut ctx, &mut state, step_num, total)?,
        };

        // Clear one-shot notices after the user moves off the step.
        ctx.notice = None;
        match res {
            StepResult::Next => {
                let updated = active_steps(&state);
                let cur = updated.iter().position(|&s| s == step).unwrap_or(idx);
                if cur + 1 < updated.len() {
                    step = updated[cur + 1];
                }
            }
            StepResult::Back => {
                if idx > 0 {
                    step = steps[idx - 1];
                }
            }
            StepResult::Restart => {
                state = initial_state.clone();
                step = Step::Face;
                ctx.notice = Some("Restarted from the beginning.".to_string());
            }
            StepResult::Quit => {
                drop(ctx);
                println!("Setup cancelled — no changes written.");
                return Ok(());
            }
            StepResult::Save => break state,
        }
    };

    let cfg = saved_state.to_config();
    let backup = config::write_to(&ctx.config_path, &cfg)?;
    let systemd_status = if opts.setup_systemd {
        step_systemd(&mut ctx, &saved_state)?
    } else {
        SystemdStatus::Skipped
    };

    let config_path = ctx.config_path.clone();
    let color = ctx.color;
    drop(ctx);

    print_done_summary(&config_path, backup.as_deref(), &saved_state, &systemd_status, color);
    Ok(())
}

fn load_initial_config(path: &Path) -> (Config, bool, Option<String>) {
    let existed = path.exists();
    match config::load_from(path) {
        Ok(cfg) => (cfg, existed, None),
        Err(e) => (
            Config::default(),
            existed,
            Some(format!(
                "Could not parse existing {}: {e:#}. Starting from defaults.",
                path.display()
            )),
        ),
    }
}

fn step_face(
    ctx: &mut WizardCtx,
    state: &mut WizardState,
    num: usize,
    total: usize,
) -> Result<StepResult> {
    let choices = [ClockFace::SevenSeg, ClockFace::Minimal];
    let mut cursor = choices.iter().position(|&f| f == state.face).unwrap_or(0);
    let options = vec![
        SelectOption::new("Seven-segment", "Classic vector digits with optional glow and slant")
            .with_badge(if state.face == ClockFace::SevenSeg { "current" } else { "default" }),
        SelectOption::new("Minimal", "Large clean typography using the embedded font")
            .with_badge(if state.face == ClockFace::Minimal { "current" } else { "" }),
    ];
    let meta = ScreenMeta {
        step_num: num,
        total_steps: total,
        title: "Choose a clock face",
        subtitle: "Move with arrow keys to preview each face live.",
        preview_label: "face",
        preview_night: false,
        preview_odd_second: false,
        extra_chrome_rows: 0,
    };

    match run_select(ctx, &meta, &options, &mut cursor, |sel| {
        let mut p = state.clone();
        p.face = choices[sel];
        p
    })? {
        SelectOutcome::Picked(i) => {
            state.face = choices[i];
            Ok(StepResult::Next)
        }
        SelectOutcome::Back => Ok(StepResult::Back),
        SelectOutcome::Restart => Ok(StepResult::Restart),
        SelectOutcome::Quit => Ok(StepResult::Quit),
    }
}

fn step_color(
    ctx: &mut WizardCtx,
    state: &mut WizardState,
    num: usize,
    total: usize,
) -> Result<StepResult> {
    const PRESETS: [(&str, [u8; 3], &str); 6] = [
        ("Amber", [0xff, 0xb0, 0x00], "Warm retro CRT / OLED glow"),
        ("Green", [0x39, 0xff, 0x88], "Classic phosphor terminal green"),
        ("Ice", [0x7d, 0xd3, 0xfc], "Cool crisp sky blue"),
        ("Rose", [0xff, 0x6b, 0x8b], "Soft coral pink"),
        ("Violet", [0xb7, 0x94, 0xf6], "Muted lavender"),
        ("White", [0xf2, 0xf2, 0xf2], "Clean neutral white"),
    ];
    let mut cursor =
        PRESETS.iter().position(|&(_, rgb, _)| rgb == state.color).unwrap_or(PRESETS.len());
    let mut options: Vec<SelectOption> = PRESETS
        .iter()
        .map(|&(name, rgb, desc)| {
            let badge = if rgb == state.color { "current" } else { "" };
            SelectOption::new(name, desc).with_swatch(rgb).with_badge(badge)
        })
        .collect();
    let custom_label = if PRESETS.iter().any(|&(_, rgb, _)| rgb == state.color) {
        "Custom hex color".to_string()
    } else {
        format!("Custom ({})", clock::format_hex(state.color))
    };
    let custom_opt = SelectOption::new(custom_label, "Enter any #rrggbb value")
        .with_swatch(state.color)
        .with_badge(if PRESETS.iter().any(|&(_, rgb, _)| rgb == state.color) {
            ""
        } else {
            "current"
        });
    options.push(custom_opt);

    let meta = ScreenMeta {
        step_num: num,
        total_steps: total,
        title: "Choose an accent color",
        subtitle: "Sets the color of the clock digits, seconds bar, and labels.",
        preview_label: "color",
        preview_night: false,
        preview_odd_second: false,
        extra_chrome_rows: 0,
    };

    loop {
        match run_select(ctx, &meta, &options, &mut cursor, |sel| {
            let mut p = state.clone();
            if sel < PRESETS.len() {
                p.color = PRESETS[sel].1;
            }
            p
        })? {
            SelectOutcome::Picked(i) if i < PRESETS.len() => {
                state.color = PRESETS[i].1;
                return Ok(StepResult::Next);
            }
            SelectOutcome::Picked(_) => {
                if let Some(rgb) = prompt_validated(
                    ctx,
                    "Accent color (name or #rrggbb, Enter to go back): ",
                    clock::parse_color,
                )? {
                    state.color = rgb;
                    return Ok(StepResult::Next);
                }
            }
            SelectOutcome::Back => return Ok(StepResult::Back),
            SelectOutcome::Restart => return Ok(StepResult::Restart),
            SelectOutcome::Quit => return Ok(StepResult::Quit),
        }
    }
}

fn step_background(
    ctx: &mut WizardCtx,
    state: &mut WizardState,
    num: usize,
    total: usize,
) -> Result<StepResult> {
    const PRESETS: [(&str, [u8; 3], &str); 3] = [
        ("Pure black", [0x00, 0x00, 0x00], "#000000 — best for OLED (pixels fully off)"),
        ("Charcoal", [0x0a, 0x0a, 0x0c], "#0a0a0c — subtle lifted dark grey"),
        ("Midnight blue", [0x06, 0x0a, 0x14], "#060a14 — deep cool navy"),
    ];
    let mut cursor =
        PRESETS.iter().position(|&(_, rgb, _)| rgb == state.background).unwrap_or(PRESETS.len());
    let mut options: Vec<SelectOption> =
        PRESETS
            .iter()
            .map(|&(name, rgb, desc)| {
                SelectOption::new(name, desc)
                    .with_swatch(rgb)
                    .with_badge(if rgb == state.background { "current" } else { "" })
            })
            .collect();
    let is_custom = !PRESETS.iter().any(|&(_, rgb, _)| rgb == state.background);
    options.push(
        SelectOption::new(
            if is_custom {
                format!("Custom ({})", clock::format_hex(state.background))
            } else {
                "Custom hex color".to_string()
            },
            "Enter any #rrggbb background",
        )
        .with_swatch(state.background)
        .with_badge(if is_custom { "current" } else { "" }),
    );

    let meta = ScreenMeta {
        step_num: num,
        total_steps: total,
        title: "Choose a background color",
        subtitle: "Pure black is recommended for OLED panels.",
        preview_label: "background",
        preview_night: false,
        preview_odd_second: false,
        extra_chrome_rows: 0,
    };

    loop {
        match run_select(ctx, &meta, &options, &mut cursor, |sel| {
            let mut p = state.clone();
            if sel < PRESETS.len() {
                p.background = PRESETS[sel].1;
            }
            p
        })? {
            SelectOutcome::Picked(i) if i < PRESETS.len() => {
                state.background = PRESETS[i].1;
                return Ok(StepResult::Next);
            }
            SelectOutcome::Picked(_) => {
                if let Some(rgb) = prompt_validated(
                    ctx,
                    "Background color (name or #rrggbb, Enter to go back): ",
                    clock::parse_color,
                )? {
                    state.background = rgb;
                    return Ok(StepResult::Next);
                }
            }
            SelectOutcome::Back => return Ok(StepResult::Back),
            SelectOutcome::Restart => return Ok(StepResult::Restart),
            SelectOutcome::Quit => return Ok(StepResult::Quit),
        }
    }
}

fn step_time_format(
    ctx: &mut WizardCtx,
    state: &mut WizardState,
    num: usize,
    total: usize,
) -> Result<StepResult> {
    let mut cursor = usize::from(state.twelve_hour);
    let options = vec![
        SelectOption::new("24-hour", "Example: 21:47").with_badge(if !state.twelve_hour {
            "current"
        } else {
            ""
        }),
        SelectOption::new("12-hour", "Example: 9:47 PM").with_badge(if state.twelve_hour {
            "current"
        } else {
            ""
        }),
    ];
    let meta = ScreenMeta {
        step_num: num,
        total_steps: total,
        title: "Choose a time format",
        subtitle: "12-hour mode adds an AM / PM label above the minutes.",
        preview_label: "format",
        preview_night: false,
        preview_odd_second: false,
        extra_chrome_rows: 0,
    };
    match run_select(ctx, &meta, &options, &mut cursor, |sel| {
        let mut p = state.clone();
        p.twelve_hour = sel == 1;
        p
    })? {
        SelectOutcome::Picked(i) => {
            state.twelve_hour = i == 1;
            Ok(StepResult::Next)
        }
        SelectOutcome::Back => Ok(StepResult::Back),
        SelectOutcome::Restart => Ok(StepResult::Restart),
        SelectOutcome::Quit => Ok(StepResult::Quit),
    }
}

fn step_seconds(
    ctx: &mut WizardCtx,
    state: &mut WizardState,
    num: usize,
    total: usize,
) -> Result<StepResult> {
    let choices = [SecondsStyle::Bar, SecondsStyle::Digits, SecondsStyle::Off];
    let mut cursor = choices.iter().position(|&s| s == state.seconds).unwrap_or(0);
    let options = vec![
        SelectOption::new("Progress bar", "Thin sweeping bar below the clock")
            .with_badge(if state.seconds == SecondsStyle::Bar { "current" } else { "" }),
        SelectOption::new("Digits", "Smaller seconds readout under the clock")
            .with_badge(if state.seconds == SecondsStyle::Digits { "current" } else { "" }),
        SelectOption::new("Off", "Show hours and minutes only")
            .with_badge(if state.seconds == SecondsStyle::Off { "current" } else { "" }),
    ];
    let meta = ScreenMeta {
        step_num: num,
        total_steps: total,
        title: "How should seconds be displayed?",
        subtitle: "The preview is paused at :42 so you can compare each style.",
        preview_label: "seconds",
        preview_night: false,
        preview_odd_second: false,
        extra_chrome_rows: 0,
    };
    match run_select(ctx, &meta, &options, &mut cursor, |sel| {
        let mut p = state.clone();
        p.seconds = choices[sel];
        p
    })? {
        SelectOutcome::Picked(i) => {
            state.seconds = choices[i];
            Ok(StepResult::Next)
        }
        SelectOutcome::Back => Ok(StepResult::Back),
        SelectOutcome::Restart => Ok(StepResult::Restart),
        SelectOutcome::Quit => Ok(StepResult::Quit),
    }
}

fn step_date(
    ctx: &mut WizardCtx,
    state: &mut WizardState,
    num: usize,
    total: usize,
) -> Result<StepResult> {
    const PRESETS: [(&str, &str); 4] = [
        ("Full date", "%A · %-d %B %Y"),
        ("Short date", "%a · %-d %b"),
        ("ISO numeric", "%Y-%m-%d"),
        ("Weekday & month", "%A · %B %-d"),
    ];
    let sample = sample_datetime(SAMPLE_HOUR, SAMPLE_MIN, SAMPLE_SEC_EVEN);
    let matched = if !state.date {
        Some(PRESETS.len())
    } else {
        PRESETS.iter().position(|&(_, fmt)| fmt == state.date_format)
    };
    let mut cursor = matched.unwrap_or(PRESETS.len() + 1);

    let mut options: Vec<SelectOption> = PRESETS
        .iter()
        .enumerate()
        .map(|(i, &(label, fmt))| {
            let example = locale::format_date(&sample, fmt, &ctx.lang);
            SelectOption::new(label, example).with_badge(if matched == Some(i) {
                "current"
            } else {
                ""
            })
        })
        .collect();
    options.push(
        SelectOption::new("Hidden", "Do not show a date line").with_badge(if !state.date {
            "current"
        } else {
            ""
        }),
    );
    let is_custom = state.date && matched.is_none();
    options.push(
        SelectOption::new(
            if is_custom {
                format!("Custom ({})", state.date_format)
            } else {
                "Custom strftime pattern".to_string()
            },
            if is_custom {
                locale::format_date(&sample, &state.date_format, &ctx.lang)
            } else {
                "e.g. %a %d/%m/%Y".to_string()
            },
        )
        .with_badge(if is_custom { "current" } else { "" }),
    );

    let meta = ScreenMeta {
        step_num: num,
        total_steps: total,
        title: "Choose a date format",
        subtitle: "Weekday and month names automatically follow your system locale.",
        preview_label: "date",
        preview_night: false,
        preview_odd_second: false,
        extra_chrome_rows: 0,
    };

    loop {
        match run_select(ctx, &meta, &options, &mut cursor, |sel| {
            let mut p = state.clone();
            if sel < PRESETS.len() {
                p.date = true;
                p.date_format = PRESETS[sel].1.to_string();
            } else if sel == PRESETS.len() {
                p.date = false;
            }
            p
        })? {
            SelectOutcome::Picked(i) if i < PRESETS.len() => {
                state.date = true;
                state.date_format = PRESETS[i].1.to_string();
                return Ok(StepResult::Next);
            }
            SelectOutcome::Picked(i) if i == PRESETS.len() => {
                state.date = false;
                return Ok(StepResult::Next);
            }
            SelectOutcome::Picked(_) => {
                if let Some(fmt) = prompt_validated(
                    ctx,
                    "strftime pattern (Enter to go back): ",
                    clock::validate_date_format,
                )? {
                    state.date = true;
                    state.date_format = fmt;
                    return Ok(StepResult::Next);
                }
            }
            SelectOutcome::Back => return Ok(StepResult::Back),
            SelectOutcome::Restart => return Ok(StepResult::Restart),
            SelectOutcome::Quit => return Ok(StepResult::Quit),
        }
    }
}

fn step_brightness(
    ctx: &mut WizardCtx,
    state: &mut WizardState,
    num: usize,
    total: usize,
) -> Result<StepResult> {
    const PRESETS: [(&str, f32, &str); 5] = [
        ("100%", 1.0, "Full brightness"),
        ("80%", 0.8, "Slightly softer"),
        ("60%", 0.6, "Gentle for dim rooms"),
        ("40%", 0.4, "Low glow"),
        ("20%", 0.2, "Ultra dim"),
    ];
    let matched = PRESETS.iter().position(|&(_, v, _)| (v - state.brightness).abs() < 0.005);
    let mut cursor = matched.unwrap_or(PRESETS.len());
    let mut options: Vec<SelectOption> = PRESETS
        .iter()
        .enumerate()
        .map(|(i, &(label, _, desc))| {
            SelectOption::new(label, desc).with_badge(if matched == Some(i) {
                "current"
            } else {
                ""
            })
        })
        .collect();
    options.push(
        SelectOption::new(
            if matched.is_none() {
                format!("Custom ({:.0}%)", state.brightness * 100.0)
            } else {
                "Custom brightness".to_string()
            },
            "Any value from 0.05 to 1.0",
        )
        .with_badge(if matched.is_none() { "current" } else { "" }),
    );

    let meta = ScreenMeta {
        step_num: num,
        total_steps: total,
        title: "Choose overall brightness",
        subtitle: "Dims the clock smoothly toward your background color.",
        preview_label: "brightness",
        preview_night: false,
        preview_odd_second: false,
        extra_chrome_rows: 0,
    };

    loop {
        match run_select(ctx, &meta, &options, &mut cursor, |sel| {
            let mut p = state.clone();
            if sel < PRESETS.len() {
                p.brightness = PRESETS[sel].1;
            }
            p
        })? {
            SelectOutcome::Picked(i) if i < PRESETS.len() => {
                state.brightness = PRESETS[i].1;
                return Ok(StepResult::Next);
            }
            SelectOutcome::Picked(_) => {
                if let Some(v) = prompt_validated(
                    ctx,
                    "Brightness multiplier 0.05..=1.0 (Enter to go back): ",
                    clock::parse_brightness,
                )? {
                    state.brightness = v;
                    return Ok(StepResult::Next);
                }
            }
            SelectOutcome::Back => return Ok(StepResult::Back),
            SelectOutcome::Restart => return Ok(StepResult::Restart),
            SelectOutcome::Quit => return Ok(StepResult::Quit),
        }
    }
}

fn step_night_dim(
    ctx: &mut WizardCtx,
    state: &mut WizardState,
    num: usize,
    total: usize,
) -> Result<StepResult> {
    const PRESETS: [(&str, Option<f32>, &str); 4] = [
        ("Off", None, "Same brightness day and night"),
        ("50% at night", Some(0.5), "Half brightness during night hours"),
        ("35% at night", Some(0.35), "Gentle bedside dimming"),
        ("20% at night", Some(0.2), "Very dim overnight"),
    ];
    let matched = PRESETS.iter().position(|&(_, v, _)| match (v, state.night_dim) {
        (None, None) => true,
        (Some(a), Some(b)) => (a - b).abs() < 0.005,
        _ => false,
    });
    let mut cursor = matched.unwrap_or(PRESETS.len());
    let mut options: Vec<SelectOption> = PRESETS
        .iter()
        .enumerate()
        .map(|(i, &(label, _, desc))| {
            SelectOption::new(label, desc).with_badge(if matched == Some(i) {
                "current"
            } else {
                ""
            })
        })
        .collect();
    options.push(
        SelectOption::new(
            if matched.is_none() {
                format!("Custom ({:.0}% at night)", state.night_dim.unwrap_or(0.35) * 100.0)
            } else {
                "Custom night multiplier".to_string()
            },
            "Any value from 0.05 to 1.0",
        )
        .with_badge(if matched.is_none() { "current" } else { "" }),
    );

    let meta = ScreenMeta {
        step_num: num,
        total_steps: total,
        title: "Enable automatic night-time dimming?",
        subtitle: "Preview simulates local night hours so you can see the effect.",
        preview_label: "night dim",
        preview_night: true,
        preview_odd_second: false,
        extra_chrome_rows: 0,
    };

    loop {
        match run_select(ctx, &meta, &options, &mut cursor, |sel| {
            let mut p = state.clone();
            if sel < PRESETS.len() {
                p.night_dim = PRESETS[sel].1;
            }
            p
        })? {
            SelectOutcome::Picked(i) if i < PRESETS.len() => {
                state.night_dim = PRESETS[i].1;
                return Ok(StepResult::Next);
            }
            SelectOutcome::Picked(_) => {
                if let Some(v) = prompt_validated(
                    ctx,
                    "Night dimming multiplier 0.05..=1.0 (Enter to go back): ",
                    clock::parse_brightness,
                )? {
                    state.night_dim = Some(v);
                    return Ok(StepResult::Next);
                }
            }
            SelectOutcome::Back => return Ok(StepResult::Back),
            SelectOutcome::Restart => return Ok(StepResult::Restart),
            SelectOutcome::Quit => return Ok(StepResult::Quit),
        }
    }
}

fn step_night_hours(
    ctx: &mut WizardCtx,
    state: &mut WizardState,
    num: usize,
    total: usize,
) -> Result<StepResult> {
    const PRESETS: [(&str, &str); 4] = [
        ("22:00-07:00", "Standard night window"),
        ("21:00-07:00", "Early evening to morning"),
        ("23:00-06:00", "Late night only"),
        ("20:00-08:00", "Extended dark hours"),
    ];
    let current = clock::format_night_hours(state.night_hours);
    let matched = PRESETS.iter().position(|&(w, _)| w == current);
    let mut cursor = matched.unwrap_or(PRESETS.len());
    let mut options: Vec<SelectOption> = PRESETS
        .iter()
        .enumerate()
        .map(|(i, &(window, desc))| {
            SelectOption::new(window, desc).with_badge(if matched == Some(i) {
                "current"
            } else {
                ""
            })
        })
        .collect();
    options.push(
        SelectOption::new(
            if matched.is_none() {
                format!("Custom ({current})")
            } else {
                "Custom window".to_string()
            },
            "Local 24-hour range as HH:MM-HH:MM",
        )
        .with_badge(if matched.is_none() { "current" } else { "" }),
    );

    let meta = ScreenMeta {
        step_num: num,
        total_steps: total,
        title: "When should night dimming apply?",
        subtitle: "Ranges crossing midnight (like 22:00-07:00) work automatically.",
        preview_label: "night hours",
        preview_night: true,
        preview_odd_second: false,
        extra_chrome_rows: 0,
    };

    loop {
        match run_select(ctx, &meta, &options, &mut cursor, |sel| {
            let mut p = state.clone();
            if sel < PRESETS.len() {
                if let Ok(nh) = clock::parse_night_hours(PRESETS[sel].0) {
                    p.night_hours = nh;
                }
            }
            p
        })? {
            SelectOutcome::Picked(i) if i < PRESETS.len() => {
                state.night_hours = clock::parse_night_hours(PRESETS[i].0).expect("valid preset");
                return Ok(StepResult::Next);
            }
            SelectOutcome::Picked(_) => {
                if let Some(nh) = prompt_validated(
                    ctx,
                    "Night hours as HH:MM-HH:MM (Enter to go back): ",
                    clock::parse_night_hours,
                )? {
                    state.night_hours = nh;
                    return Ok(StepResult::Next);
                }
            }
            SelectOutcome::Back => return Ok(StepResult::Back),
            SelectOutcome::Restart => return Ok(StepResult::Restart),
            SelectOutcome::Quit => return Ok(StepResult::Quit),
        }
    }
}

#[derive(Clone, Copy)]
enum EffectKey {
    Glow,
    Slant,
    PulseColon,
    Fade,
    Drift,
    Battery,
}

fn step_effects(
    ctx: &mut WizardCtx,
    state: &mut WizardState,
    num: usize,
    total: usize,
) -> Result<StepResult> {
    let mut keys = Vec::new();
    if state.face == ClockFace::SevenSeg {
        keys.push(EffectKey::Glow);
        keys.push(EffectKey::Slant);
    }
    keys.extend([EffectKey::PulseColon, EffectKey::Fade, EffectKey::Drift, EffectKey::Battery]);

    let battery_hint = match &ctx.detected_battery {
        Some(label) => format!("Detected battery: {label}"),
        None => "No system battery detected (ignored on desktops)".to_string(),
    };
    let mut cursor = 0usize;

    loop {
        let items: Vec<(String, String, bool)> = keys
            .iter()
            .map(|&k| match k {
                EffectKey::Glow => (
                    "Soft glow".to_string(),
                    "Subtle halo around lit seven-segment digits".to_string(),
                    state.glow,
                ),
                EffectKey::Slant => (
                    "Slanted digits".to_string(),
                    "Slightly italicised seven-segment style".to_string(),
                    state.slant,
                ),
                EffectKey::PulseColon => (
                    "Pulse colon every second".to_string(),
                    "Dim the colon on odd seconds (preview shows :43)".to_string(),
                    state.pulse_colon,
                ),
                EffectKey::Fade => (
                    "Smooth fade-in".to_string(),
                    "Gently fades in when the screensaver opens".to_string(),
                    state.fade,
                ),
                EffectKey::Drift => (
                    "Slow OLED drift".to_string(),
                    "Shifts the clock slightly once a minute to prevent burn-in".to_string(),
                    state.drift,
                ),
                EffectKey::Battery => {
                    ("Show laptop battery".to_string(), battery_hint.clone(), state.battery)
                }
            })
            .collect();

        let odd_sec = matches!(keys[cursor], EffectKey::PulseColon);
        let meta = ScreenMeta {
            step_num: num,
            total_steps: total,
            title: "Fine-tune visual polish",
            subtitle: "Space or 1-9 to toggle options · Enter to continue.",
            preview_label: "effects",
            preview_night: false,
            preview_odd_second: odd_sec,
            extra_chrome_rows: 0,
        };

        render_screen(ctx, &meta, state, |out, accent| {
            for (i, (label, hint, on)) in items.iter().enumerate() {
                let active = i == cursor;
                let ptr = if active {
                    format!("{}❯{}", ctx.color.fg(accent), ctx.color.reset())
                } else {
                    " ".to_string()
                };
                let mark = if *on {
                    format!("{}[✓]{}", ctx.color.fg(accent), ctx.color.reset())
                } else {
                    format!("{}[ ]{}", ctx.color.dim(), ctx.color.reset())
                };
                let style = if active { ctx.color.bold() } else { "" };
                let _ = writeln!(
                    out,
                    "  {ptr} {}{}{} {mark} {style}{label}{}  {}{hint}{}",
                    ctx.color.dim(),
                    i + 1,
                    ctx.color.reset(),
                    ctx.color.reset(),
                    ctx.color.dim(),
                    ctx.color.reset(),
                );
            }
            let _ = write!(
                out,
                "\n  {}↑/↓ move · Space/1-{} toggle · Enter continue · b back · r restart · q quit{}\n",
                ctx.color.dim(),
                items.len(),
                ctx.color.reset()
            );
        })?;

        match read_key()? {
            Key::Up => cursor = cursor.checked_sub(1).unwrap_or(keys.len() - 1),
            Key::Down => cursor = (cursor + 1) % keys.len(),
            Key::Space => toggle_effect(state, keys[cursor]),
            Key::Digit(n) if n < keys.len() => {
                cursor = n;
                toggle_effect(state, keys[n]);
            }
            Key::Enter => return Ok(StepResult::Next),
            Key::Back => return Ok(StepResult::Back),
            Key::Restart => return Ok(StepResult::Restart),
            Key::Quit => return Ok(StepResult::Quit),
            _ => {}
        }
    }
}

fn toggle_effect(state: &mut WizardState, key: EffectKey) {
    match key {
        EffectKey::Glow => state.glow = !state.glow,
        EffectKey::Slant => state.slant = !state.slant,
        EffectKey::PulseColon => state.pulse_colon = !state.pulse_colon,
        EffectKey::Fade => state.fade = !state.fade,
        EffectKey::Drift => state.drift = !state.drift,
        EffectKey::Battery => state.battery = !state.battery,
    }
}

fn step_timeout(
    ctx: &mut WizardCtx,
    state: &mut WizardState,
    num: usize,
    total: usize,
) -> Result<StepResult> {
    const PRESETS: [(&str, u64, &str); 6] = [
        ("1 minute", 60, "60 seconds"),
        ("2 minutes", 120, "120 seconds"),
        ("5 minutes", 300, "300 seconds"),
        ("10 minutes", 600, "600 seconds"),
        ("15 minutes", 900, "900 seconds"),
        ("30 minutes", 1800, "1800 seconds"),
    ];
    let matched = PRESETS.iter().position(|&(_, s, _)| s == state.timeout);
    let mut cursor = matched.unwrap_or(PRESETS.len());
    let mut options: Vec<SelectOption> = PRESETS
        .iter()
        .enumerate()
        .map(|(i, &(label, _, desc))| {
            SelectOption::new(label, desc).with_badge(if matched == Some(i) {
                "current"
            } else {
                ""
            })
        })
        .collect();
    options.push(
        SelectOption::new(
            if matched.is_none() {
                format!("Custom ({})", format_timeout(state.timeout))
            } else {
                "Custom timeout".to_string()
            },
            "Enter seconds of inactivity",
        )
        .with_badge(if matched.is_none() { "current" } else { "" }),
    );

    let meta = ScreenMeta {
        step_num: num,
        total_steps: total,
        title: "Start the screensaver after how long idle?",
        subtitle: "Used by `waysaver daemon`. Set your lock timer longer if you also lock.",
        preview_label: "timeout",
        preview_night: false,
        preview_odd_second: false,
        extra_chrome_rows: 0,
    };

    loop {
        match run_select(ctx, &meta, &options, &mut cursor, |_| state.clone())? {
            SelectOutcome::Picked(i) if i < PRESETS.len() => {
                state.timeout = PRESETS[i].1;
                return Ok(StepResult::Next);
            }
            SelectOutcome::Picked(_) => {
                if let Some(secs) = prompt_validated(
                    ctx,
                    "Idle timeout in seconds (Enter to go back): ",
                    parse_custom_timeout,
                )? {
                    state.timeout = secs;
                    return Ok(StepResult::Next);
                }
            }
            SelectOutcome::Back => return Ok(StepResult::Back),
            SelectOutcome::Restart => return Ok(StepResult::Restart),
            SelectOutcome::Quit => return Ok(StepResult::Quit),
        }
    }
}

fn step_review(
    ctx: &mut WizardCtx,
    state: &mut WizardState,
    num: usize,
    total: usize,
) -> Result<StepResult> {
    let can_preview = ctx.allow_preview && ctx.wayland_available;
    let mut actions: Vec<(&str, &str, ReviewAction)> = vec![(
        "Save configuration",
        if ctx.config_existed {
            "Updates config.toml (backs up existing file to .bak)"
        } else {
            "Writes your new config.toml"
        },
        ReviewAction::Save,
    )];
    if can_preview {
        actions.push((
            "Preview full-screen now",
            "Opens waysaver on your monitor (press any key to return)",
            ReviewAction::Preview,
        ));
    }
    actions.push(("Go back and tweak", "Return to the previous step", ReviewAction::Back));
    actions.push(("Start over", "Reset wizard choices and begin at step 1", ReviewAction::Restart));
    actions.push(("Quit without saving", "Exit and leave files unchanged", ReviewAction::Quit));

    let mut cursor = 0usize;
    let summary_lines = build_summary_lines(state, &ctx.config_path);

    loop {
        let meta = ScreenMeta {
            step_num: num,
            total_steps: total,
            title: "Review your setup",
            subtitle: "Everything is ready to save.",
            preview_label: "final preview",
            preview_night: false,
            preview_odd_second: false,
            extra_chrome_rows: summary_lines.len() + 1,
        };

        render_screen(ctx, &meta, state, |out, accent| {
            for line in &summary_lines {
                let _ = writeln!(out, "  {}{line}{}", ctx.color.dim(), ctx.color.reset());
            }
            out.push('\n');
            for (i, &(label, hint, _)) in actions.iter().enumerate() {
                draw_option_row(
                    out,
                    ctx.color,
                    accent,
                    i,
                    i == cursor,
                    &SelectOption::new(label, hint),
                );
            }
            let _ = write!(
                out,
                "\n  {}↑/↓ move · 1-{} jump · Enter select · b back · r restart · q quit{}\n",
                ctx.color.dim(),
                actions.len(),
                ctx.color.reset()
            );
        })?;

        let chosen = match read_key()? {
            Key::Up => {
                cursor = cursor.checked_sub(1).unwrap_or(actions.len() - 1);
                continue;
            }
            Key::Down => {
                cursor = (cursor + 1) % actions.len();
                continue;
            }
            Key::Digit(n) if n < actions.len() => {
                cursor = n;
                actions[n].2
            }
            Key::Enter => actions[cursor].2,
            Key::Back => ReviewAction::Back,
            Key::Restart => ReviewAction::Restart,
            Key::Quit => ReviewAction::Quit,
            _ => continue,
        };

        match chosen {
            ReviewAction::Save => return Ok(StepResult::Save),
            ReviewAction::Preview => {
                let style = state.to_style(&ctx.lang);
                let res = ctx.term.with_normal_screen(|| saver::run(style));
                if let Err(e) = res {
                    ctx.notice = Some(format!("Full-screen preview failed: {e:#}"));
                }
            }
            ReviewAction::Back => return Ok(StepResult::Back),
            ReviewAction::Restart => return Ok(StepResult::Restart),
            ReviewAction::Quit => return Ok(StepResult::Quit),
        }
    }
}

#[derive(Clone, Copy)]
enum ReviewAction {
    Save,
    Preview,
    Back,
    Restart,
    Quit,
}

enum SystemdStatus {
    EnabledAndStarted(PathBuf),
    UnitWrittenOnly(PathBuf),
    Failed(PathBuf, String),
    Unavailable,
    Skipped,
}

fn step_systemd(ctx: &mut WizardCtx, state: &WizardState) -> Result<SystemdStatus> {
    if !command_exists("systemctl") {
        return Ok(SystemdStatus::Unavailable);
    }
    let unit_path = match systemd_unit_path() {
        Some(p) => p,
        None => return Ok(SystemdStatus::Unavailable),
    };
    let exe = env::current_exe().context("resolving waysaver executable path")?;
    let unit_exists = unit_path.exists();

    let options = vec![
        SelectOption::new(
            if unit_exists {
                "Update & restart waysaver.service"
            } else {
                "Enable & start waysaver.service"
            },
            "Starts waysaver daemon at login with your new settings",
        )
        .with_badge("recommended"),
        SelectOption::new(
            "Write service file only",
            "Saves the unit file without starting or enabling it now",
        ),
        SelectOption::new("Skip systemd setup", "Manage waysaver daemon yourself"),
    ];
    let mut cursor = 0usize;
    let meta = ScreenMeta {
        step_num: 1,
        total_steps: 1,
        title: "Config saved! Set up the systemd user service?",
        subtitle: "Runs `waysaver daemon` automatically when you log in.",
        preview_label: "saved",
        preview_night: false,
        preview_odd_second: false,
        extra_chrome_rows: 0,
    };

    let choice = loop {
        match run_select(ctx, &meta, &options, &mut cursor, |_| state.clone())? {
            SelectOutcome::Picked(i) => break i,
            SelectOutcome::Back | SelectOutcome::Quit => break 2,
            SelectOutcome::Restart => continue,
        }
    };

    if choice == 2 {
        return Ok(SystemdStatus::Skipped);
    }

    if let Some(parent) = unit_path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("creating directory {}", parent.display()))?;
    }
    fs::write(&unit_path, systemd_unit_content(&exe))
        .with_context(|| format!("writing {}", unit_path.display()))?;

    if choice == 1 {
        return Ok(SystemdStatus::UnitWrittenOnly(unit_path));
    }

    match enable_and_restart_service() {
        Ok(()) => Ok(SystemdStatus::EnabledAndStarted(unit_path)),
        Err(msg) => Ok(SystemdStatus::Failed(unit_path, msg)),
    }
}

fn enable_and_restart_service() -> std::result::Result<(), String> {
    let cmds: [&[&str]; 3] = [
        &["--user", "daemon-reload"],
        &["--user", "enable", "waysaver.service"],
        &["--user", "restart", "waysaver.service"],
    ];
    for args in cmds {
        let out = Command::new("systemctl")
            .args(args)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .map_err(|e| format!("failed to run systemctl: {e}"))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(if err.is_empty() {
                format!("systemctl {} exited with {}", args.join(" "), out.status)
            } else {
                err
            });
        }
    }
    Ok(())
}

fn systemd_unit_path() -> Option<PathBuf> {
    let config_root = env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
        env::var_os("HOME").filter(|v| !v.is_empty()).map(|h| PathBuf::from(h).join(".config"))
    })?;
    Some(config_root.join("systemd/user/waysaver.service"))
}

/// Format a systemd user unit executing `exe daemon`, escaping systemd specifiers and quotes.
fn systemd_unit_content(exe: &Path) -> String {
    let raw = exe.to_string_lossy();
    let escaped = raw.replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%");
    format!(
        "\
[Unit]
Description=waysaver idle daemon (Wayland screensaver and clock)
PartOf=graphical-session.target
After=graphical-session.target
ConditionEnvironment=WAYLAND_DISPLAY

[Service]
ExecStart=\"{escaped}\" daemon
Restart=on-failure
RestartSec=3

[Install]
WantedBy=graphical-session.target
"
    )
}

fn command_exists(name: &str) -> bool {
    let Some(path) = env::var_os("PATH") else { return false };
    env::split_paths(&path).any(|dir| {
        let candidate = dir.join(name);
        candidate.is_file()
    })
}

fn run_select(
    ctx: &mut WizardCtx,
    meta: &ScreenMeta<'_>,
    options: &[SelectOption],
    cursor: &mut usize,
    preview_fn: impl Fn(usize) -> WizardState,
) -> Result<SelectOutcome> {
    if *cursor >= options.len() {
        *cursor = 0;
    }
    loop {
        let preview_state = preview_fn(*cursor);
        render_screen(ctx, meta, &preview_state, |out, accent| {
            for (i, opt) in options.iter().enumerate() {
                draw_option_row(out, ctx.color, accent, i, i == *cursor, opt);
            }
            let _ = write!(
                out,
                "\n  {}↑/↓ move · 1-{} jump · Enter select · b back · r restart · q quit{}\n",
                ctx.color.dim(),
                options.len(),
                ctx.color.reset()
            );
        })?;

        match read_key()? {
            Key::Up => *cursor = cursor.checked_sub(1).unwrap_or(options.len() - 1),
            Key::Down => *cursor = (*cursor + 1) % options.len(),
            Key::Digit(n) if n < options.len() => {
                *cursor = n;
                return Ok(SelectOutcome::Picked(n));
            }
            Key::Enter => return Ok(SelectOutcome::Picked(*cursor)),
            Key::Back => return Ok(SelectOutcome::Back),
            Key::Restart => return Ok(SelectOutcome::Restart),
            Key::Quit => return Ok(SelectOutcome::Quit),
            Key::Space | Key::Digit(_) => {}
        }
    }
}

fn draw_option_row(
    out: &mut String,
    color: ColorMode,
    accent: [u8; 3],
    idx: usize,
    active: bool,
    opt: &SelectOption,
) {
    let ptr =
        if active { format!("{}❯{}", color.fg(accent), color.reset()) } else { " ".to_string() };
    let radio = if active {
        format!("{}(●){}", color.fg(accent), color.reset())
    } else {
        format!("{}( ){}", color.dim(), color.reset())
    };
    let swatch = match opt.swatch {
        Some(rgb) if color != ColorMode::Plain => {
            format!(" {}██{} ", color.fg(rgb), color.reset())
        }
        _ => " ".to_string(),
    };
    let label_style = if active { color.bold() } else { "" };
    let badge = match opt.badge {
        Some(b) if !b.is_empty() => {
            format!(" {}[{b}]{}", color.fg(accent), color.reset())
        }
        _ => String::new(),
    };
    let hint = if opt.hint.is_empty() {
        String::new()
    } else {
        format!("  {}{}{}", color.dim(), opt.hint, color.reset())
    };
    let _ = writeln!(
        out,
        "  {ptr} {}{}{} {radio}{swatch}{label_style}{}{}{badge}{hint}",
        color.dim(),
        idx + 1,
        color.reset(),
        opt.label,
        color.reset(),
    );
}

fn prompt_validated<T>(
    ctx: &mut WizardCtx,
    prompt: &str,
    validate: impl Fn(&str) -> std::result::Result<T, String>,
) -> Result<Option<T>> {
    loop {
        let Some(input) = ctx.term.prompt_line(prompt, ctx.color)? else {
            return Ok(None);
        };
        match validate(&input) {
            Ok(val) => return Ok(Some(val)),
            Err(err) => {
                let mut stdout = io::stdout();
                writeln!(
                    stdout,
                    "  {}Error:{} {err}",
                    ctx.color.fg([0xff, 0x6b, 0x8b]),
                    ctx.color.reset()
                )?;
                stdout.flush()?;
            }
        }
    }
}

fn render_screen(
    ctx: &WizardCtx,
    meta: &ScreenMeta<'_>,
    preview_state: &WizardState,
    body: impl FnOnce(&mut String, [u8; 3]),
) -> Result<()> {
    let (rows, cols) = ctx.term.size();
    let accent = ui_accent(preview_state.color);
    let mut out = String::with_capacity(8192);
    out.push_str("\x1b[H\x1b[2J");

    // Header + progress bar
    let bar_w = 24usize.min(cols.saturating_sub(28)).max(8);
    let filled = (meta.step_num * bar_w) / meta.total_steps.max(1);
    let bar_filled: String = "━".repeat(filled);
    let bar_empty: String = "─".repeat(bar_w.saturating_sub(filled));
    let _ = write!(
        out,
        "\n  {}{}waysaver setup{}   {}Step {} of {}{}   {}{}{}{}{}{}\n",
        ctx.color.bold(),
        ctx.color.fg(accent),
        ctx.color.reset(),
        ctx.color.dim(),
        meta.step_num,
        meta.total_steps,
        ctx.color.reset(),
        ctx.color.fg(accent),
        bar_filled,
        ctx.color.reset(),
        ctx.color.dim(),
        bar_empty,
        ctx.color.reset(),
    );
    out.push('\n');

    if let Some(warn) = &ctx.config_warning {
        let _ =
            write!(out, "  {}! {warn}{}\n\n", ctx.color.fg([0xff, 0xb0, 0x00]), ctx.color.reset());
    }
    if let Some(note) = &ctx.notice {
        let _ = write!(out, "  {}{note}{}\n\n", ctx.color.fg(accent), ctx.color.reset());
    }

    // Live clock preview box
    render_preview_box(&mut out, ctx, preview_state, meta, rows, cols);
    out.push('\n');

    // Question heading
    let _ = writeln!(out, "  {}{}{}", ctx.color.bold(), meta.title, ctx.color.reset());
    let _ = write!(out, "  {}{}{}\n\n", ctx.color.dim(), meta.subtitle, ctx.color.reset());

    body(&mut out, accent);

    let mut stdout = io::stdout();
    stdout.write_all(out.as_bytes())?;
    stdout.flush()?;
    Ok(())
}

fn render_preview_box(
    out: &mut String,
    ctx: &WizardCtx,
    state: &WizardState,
    meta: &ScreenMeta<'_>,
    rows: usize,
    cols: usize,
) {
    let sec = if meta.preview_odd_second { SAMPLE_SEC_ODD } else { SAMPLE_SEC_EVEN };
    let when = if meta.preview_night && state.night_dim.is_some() {
        let start = state.night_hours.start_min;
        sample_datetime((start / 60) as u32, (start % 60) as u32, sec)
    } else {
        sample_datetime(SAMPLE_HOUR, SAMPLE_MIN, sec)
    };

    let face_name = match state.face {
        ClockFace::SevenSeg => "seven-seg",
        ClockFace::Minimal => "minimal",
    };
    let dim_note = match (meta.preview_night, state.night_dim) {
        (true, Some(nd)) => format!("night dim {:.0}%", nd * 100.0),
        _ => format!("{:.0}%", state.brightness * 100.0),
    };
    let time_tag = if state.twelve_hour {
        when.format("%-I:%M:%S %p").to_string()
    } else {
        when.format("%H:%M:%S").to_string()
    };
    let title = format!(
        " {} · {time_tag} · {face_name} · {} · {dim_note} ",
        meta.preview_label,
        clock::format_color(state.color),
    );

    let extra_footer = usize::from(state.date) + usize::from(state.battery);
    let reserved = 17 + extra_footer + meta.extra_chrome_rows;
    let avail_img_rows = rows.saturating_sub(reserved).min(9);

    // On very compact terminals, skip the half-block bitmap so prompts remain clean.
    if cols < 48 || avail_img_rows < 4 {
        let _ = writeln!(out, "  {}[preview:{title}]{}", ctx.color.dim(), ctx.color.reset());
        return;
    }

    let pix_h = (avail_img_rows * 2).min(18) as u32;
    let pix_w = ((pix_h as usize) * 4).clamp(44, 64).min(cols.saturating_sub(6)) as u32;
    let inner_w = pix_w as usize;

    let top_dash = inner_w.saturating_sub(title.chars().count() + 1);
    let _ = writeln!(
        out,
        "  {}╭─{}{}{}{}╮{}",
        ctx.color.dim(),
        ctx.color.reset(),
        title,
        ctx.color.dim(),
        "─".repeat(top_dash),
        ctx.color.reset(),
    );

    let effective_mult = match (meta.preview_night, state.night_dim) {
        (true, Some(nd)) => state.brightness * nd,
        _ => state.brightness,
    };
    let mut preview_style = state.to_style(&ctx.lang);
    preview_style.drift = false;
    preview_style.date_format = None;
    preview_style.show_battery = false;
    let pm = render_cropped_preview(&when, &preview_style, pix_w, pix_h, effective_mult);

    let bg_code = ctx.color.bg(state.background);
    let plain_peak = color_delta_lum(state.color, state.background).max(1);
    for y in (0..pix_h).step_by(2) {
        let _ = write!(out, "  {}│{}", ctx.color.dim(), ctx.color.reset());
        render_half_block_row(out, &pm, y, ctx.color, state.background, plain_peak);
        let _ = writeln!(out, "{}│{}", ctx.color.dim(), ctx.color.reset());
    }

    let label_rgb = blend_rgb(state.background, state.color, effective_mult * 0.72);
    if state.date {
        let date_text = locale::format_date(&when, &state.date_format, &ctx.lang);
        draw_centered_preview_line(out, &date_text, inner_w, label_rgb, ctx.color, &bg_code);
    }
    if state.battery {
        let bat_text = ctx.detected_battery.as_deref().unwrap_or(SAMPLE_BATTERY_LABEL);
        let bat_rgb = blend_rgb(state.background, state.color, effective_mult * 0.55);
        draw_centered_preview_line(out, bat_text, inner_w, bat_rgb, ctx.color, &bg_code);
    }

    let _ = writeln!(out, "  {}╰{}╯{}", ctx.color.dim(), "─".repeat(inner_w), ctx.color.reset());
}

fn color_delta_lum(a: [u8; 3], b: [u8; 3]) -> u32 {
    let dr = a[0].abs_diff(b[0]) as u32;
    let dg = a[1].abs_diff(b[1]) as u32;
    let db = a[2].abs_diff(b[2]) as u32;
    (dr * 3 + dg * 6 + db) / 10
}

/// Render `clock::render_frame` at high resolution, crop tightly around the visible
/// clock face/seconds/AM-PM glyphs, and box-average into a `w × h` preview bitmap.
fn render_cropped_preview(
    when: &DateTime<Local>,
    style: &ClockStyle,
    w: u32,
    h: u32,
    effective_mult: f32,
) -> Pixmap {
    let (hi_w, hi_h) = (260u32, 130u32);
    let mut hi = Pixmap::new(hi_w, hi_h).expect("valid preview pixmap");
    clock::render_frame(&mut hi, *when, style, 1.0, None);
    let hi_data = hi.data();
    let bg = style.background;

    // Scale crop threshold with brightness so low night-dim previews still zoom cleanly.
    let thresh = ((14.0 * effective_mult).round() as u8).max(2);
    let mut min_x = hi_w;
    let mut min_y = hi_h;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    for y in 0..hi_h {
        for x in 0..hi_w {
            let i = ((y * hi_w + x) * 4) as usize;
            let delta = hi_data[i]
                .abs_diff(bg[0])
                .max(hi_data[i + 1].abs_diff(bg[1]))
                .max(hi_data[i + 2].abs_diff(bg[2]));
            if delta > thresh {
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }

    let (cx0, cy0, cx1, cy1) = if min_x <= max_x && min_y <= max_y {
        let bw = (max_x - min_x + 1) as f32;
        let bh = (max_y - min_y + 1) as f32;
        let pad_x = (bw * 0.07).max(4.0) as u32;
        let pad_y = (bh * 0.14).max(4.0) as u32;
        (
            min_x.saturating_sub(pad_x),
            min_y.saturating_sub(pad_y),
            (max_x + 1 + pad_x).min(hi_w),
            (max_y + 1 + pad_y).min(hi_h),
        )
    } else {
        (0, 0, hi_w, hi_h)
    };

    let crop_w = (cx1 - cx0).max(1) as f32;
    let crop_h = (cy1 - cy0).max(1) as f32;
    let avail_w = w.saturating_sub(4).max(1) as f32;
    let avail_h = h.max(1) as f32;
    let scale = (avail_w / crop_w).min(avail_h / crop_h);
    let draw_w = crop_w * scale;
    let draw_h = crop_h * scale;
    let off_x = (w as f32 - draw_w) / 2.0;
    let off_y = (h as f32 - draw_h) / 2.0;

    let mut out = Pixmap::new(w, h).expect("valid downsampled pixmap");
    let out_data = out.data_mut();
    for y in 0..h {
        for x in 0..w {
            let o = ((y * w + x) * 4) as usize;
            let fx0 = x as f32 - off_x;
            let fy0 = y as f32 - off_y;
            if fx0 + 1.0 <= 0.0 || fy0 + 1.0 <= 0.0 || fx0 >= draw_w || fy0 >= draw_h {
                out_data[o] = bg[0];
                out_data[o + 1] = bg[1];
                out_data[o + 2] = bg[2];
                out_data[o + 3] = 255;
                continue;
            }
            let sx0 = (cx0 as f32 + (fx0.max(0.0) / scale)).floor() as u32;
            let sx1 = ((cx0 as f32 + ((fx0 + 1.0).min(draw_w) / scale)).ceil() as u32)
                .clamp(sx0 + 1, hi_w);
            let sy0 = (cy0 as f32 + (fy0.max(0.0) / scale)).floor() as u32;
            let sy1 = ((cy0 as f32 + ((fy0 + 1.0).min(draw_h) / scale)).ceil() as u32)
                .clamp(sy0 + 1, hi_h);
            let mut sum = [0u32; 3];
            let mut count = 0u32;
            for sy in sy0..sy1 {
                for sx in sx0..sx1 {
                    let i = ((sy * hi_w + sx) * 4) as usize;
                    sum[0] += hi_data[i] as u32;
                    sum[1] += hi_data[i + 1] as u32;
                    sum[2] += hi_data[i + 2] as u32;
                    count += 1;
                }
            }
            out_data[o] = (sum[0] / count) as u8;
            out_data[o + 1] = (sum[1] / count) as u8;
            out_data[o + 2] = (sum[2] / count) as u8;
            out_data[o + 3] = 255;
        }
    }
    out
}

fn render_half_block_row(
    out: &mut String,
    pm: &Pixmap,
    y: u32,
    color: ColorMode,
    bg: [u8; 3],
    plain_peak: u32,
) {
    let w = pm.width();
    let data = pm.data();
    let px = |x: u32, yy: u32| -> [u8; 3] {
        let i = ((yy * w + x) * 4) as usize;
        [data[i], data[i + 1], data[i + 2]]
    };

    if color == ColorMode::Plain {
        const RAMP: [char; 5] = [' ', '░', '▒', '▓', '█'];
        for x in 0..w {
            let t = px(x, y);
            let b = px(x, (y + 1).min(pm.height() - 1));
            let avg = (color_delta_lum(t, bg) + color_delta_lum(b, bg)) / 2;
            let idx = ((avg * (RAMP.len() as u32 - 1) + plain_peak / 2) / plain_peak)
                .min(RAMP.len() as u32 - 1) as usize;
            out.push(RAMP[idx]);
        }
        return;
    }

    let mut prev: Option<([u8; 3], [u8; 3])> = None;
    for x in 0..w {
        let top = px(x, y);
        let bot = px(x, (y + 1).min(pm.height() - 1));
        if prev != Some((top, bot)) {
            out.push_str(&color.fg(top));
            out.push_str(&color.bg(bot));
            prev = Some((top, bot));
        }
        out.push('▀');
    }
    out.push_str(color.reset());
}

fn draw_centered_preview_line(
    out: &mut String,
    text: &str,
    inner_w: usize,
    fg: [u8; 3],
    color: ColorMode,
    bg_code: &str,
) {
    let trimmed: String = text.chars().take(inner_w.saturating_sub(2)).collect();
    let len = trimmed.chars().count();
    let left = inner_w.saturating_sub(len) / 2;
    let right = inner_w.saturating_sub(len + left);
    let _ = writeln!(
        out,
        "  {}│{}{bg_code}{}{}{}{}{}{}│{}",
        color.dim(),
        color.reset(),
        color.fg(fg),
        " ".repeat(left),
        trimmed,
        " ".repeat(right),
        color.reset(),
        color.dim(),
        color.reset(),
    );
}

fn blend_rgb(bg: [u8; 3], fg: [u8; 3], factor: f32) -> [u8; 3] {
    let f = factor.clamp(0.0, 1.0);
    [0, 1, 2]
        .map(|i| (bg[i] as f32 + (fg[i] as f32 - bg[i] as f32) * f).round().clamp(0.0, 255.0) as u8)
}

fn sample_datetime(hour: u32, minute: u32, second: u32) -> DateTime<Local> {
    Local
        .with_ymd_and_hms(SAMPLE_DATE.0, SAMPLE_DATE.1, SAMPLE_DATE.2, hour, minute, second)
        .earliest()
        .unwrap_or_else(Local::now)
}

fn format_timeout(secs: u64) -> String {
    if secs >= 60 && secs % 60 == 0 {
        let mins = secs / 60;
        if mins == 1 { "1 min".to_string() } else { format!("{mins} min") }
    } else {
        format!("{secs} s")
    }
}

fn parse_custom_timeout(s: &str) -> std::result::Result<u64, String> {
    let cleaned = s.trim().replace('_', "");
    let secs: u64 =
        cleaned.parse().map_err(|_| format!("expected a positive integer, got '{s}'"))?;
    if secs == 0 {
        return Err("timeout must be at least 1 second".to_string());
    }
    Ok(secs)
}

fn build_summary_lines(state: &WizardState, config_path: &Path) -> Vec<String> {
    let face = match state.face {
        ClockFace::SevenSeg => "seven-seg",
        ClockFace::Minimal => "minimal",
    };
    let secs = match state.seconds {
        SecondsStyle::Bar => "bar",
        SecondsStyle::Digits => "digits",
        SecondsStyle::Off => "off",
    };
    let night = match state.night_dim {
        Some(v) => format!("{:.0}% ({})", v * 100.0, clock::format_night_hours(state.night_hours)),
        None => "off".to_string(),
    };
    let date = if state.date { state.date_format.as_str() } else { "hidden" };
    let fmt = if state.twelve_hour { "12h" } else { "24h" };
    let mut extras = Vec::new();
    if state.face == ClockFace::SevenSeg {
        if state.glow {
            extras.push("glow");
        }
        if state.slant {
            extras.push("slant");
        }
    }
    if state.pulse_colon {
        extras.push("pulse");
    }
    if state.fade {
        extras.push("fade");
    }
    if state.drift {
        extras.push("drift");
    }
    if state.battery {
        extras.push("battery");
    }
    let extras_str = if extras.is_empty() { "none".to_string() } else { extras.join(", ") };
    vec![
        format!("File       {}", config_path.display()),
        format!(
            "Look       {face} · {} on {} · {fmt} · seconds: {secs}",
            clock::format_color(state.color),
            clock::format_hex(state.background),
        ),
        format!("Dimming    {:.0}% brightness · night dim: {night}", state.brightness * 100.0),
        format!("Details    date: {date} · extras: {extras_str}"),
        format!("Timeout    {} ({} s idle)", format_timeout(state.timeout), state.timeout),
    ]
}

fn print_done_summary(
    config_path: &Path,
    backup: Option<&Path>,
    state: &WizardState,
    systemd: &SystemdStatus,
    color: ColorMode,
) {
    let accent = ui_accent(state.color);
    println!("\n{}{}waysaver setup complete!{}", color.bold(), color.fg(accent), color.reset());
    println!("  Config:  {}", config_path.display());
    if let Some(bak) = backup {
        println!("  Backup:  {}", bak.display());
    }
    match systemd {
        SystemdStatus::EnabledAndStarted(p) => {
            println!("  Service: enabled & started ({})", p.display());
        }
        SystemdStatus::UnitWrittenOnly(p) => {
            println!("  Service: wrote {} (not started)", p.display());
            println!(
                "           Run: systemctl --user daemon-reload && systemctl --user enable --now waysaver.service"
            );
        }
        SystemdStatus::Failed(p, err) => {
            println!("  Service: wrote {}, could not activate automatically ({err})", p.display());
            println!(
                "           Run: systemctl --user daemon-reload && systemctl --user enable --now waysaver.service"
            );
        }
        SystemdStatus::Unavailable => {
            println!("  Service: systemctl not available (skipped)");
        }
        SystemdStatus::Skipped => {
            println!("  Service: skipped");
        }
    }
    println!("\nTry it now:  {}waysaver show{}", color.bold(), color.reset());
    println!("Reconfigure: {}waysaver setup{}\n", color.bold(), color.reset());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn active_steps_includes_night_hours_only_when_enabled() {
        let mut s = WizardState::from_config(&Config::default());
        assert!(!active_steps(&s).contains(&Step::NightHours));
        s.night_dim = Some(0.35);
        assert!(active_steps(&s).contains(&Step::NightHours));
    }

    #[test]
    fn wizard_state_round_trips_through_toml() {
        let state = WizardState {
            timeout: 600,
            face: ClockFace::Minimal,
            color: [0x7d, 0xd3, 0xfc],
            background: [0x06, 0x0a, 0x14],
            brightness: 0.8,
            night_dim: Some(0.35),
            night_hours: NightHours { start_min: 21 * 60, end_min: 6 * 60 },
            seconds: SecondsStyle::Digits,
            twelve_hour: true,
            date: true,
            date_format: "%a · %-d %b".to_string(),
            battery: true,
            drift: false,
            glow: false,
            slant: false,
            pulse_colon: true,
            fade: true,
        };
        let cfg = state.to_config();
        let toml = cfg.to_toml();
        let parsed = config::parse(&toml).unwrap();
        assert_eq!(WizardState::from_config(&parsed), state);
    }

    #[test]
    fn rgb_to_ansi256_maps_black_white_and_amber() {
        assert_eq!(rgb_to_ansi256([0, 0, 0]), 16);
        assert_eq!(rgb_to_ansi256([255, 255, 255]), 231);
        assert_eq!(rgb_to_ansi256([0xff, 0xb0, 0x00]), 214);
    }

    #[test]
    fn parses_custom_timeout() {
        assert_eq!(parse_custom_timeout("90").unwrap(), 90);
        assert_eq!(parse_custom_timeout("1_200").unwrap(), 1200);
        assert!(parse_custom_timeout("0").is_err());
        assert!(parse_custom_timeout("-5").is_err());
        assert!(parse_custom_timeout("abc").is_err());
    }

    #[test]
    fn escapes_systemd_exec_start() {
        let unit = systemd_unit_content(Path::new("/opt/my%20dir/waysaver"));
        assert!(unit.contains("ExecStart=\"/opt/my%%20dir/waysaver\" daemon"));
        assert!(unit.contains("ConditionEnvironment=WAYLAND_DISPLAY"));
    }

    #[test]
    fn preview_renders_plain_and_truecolor_frames() {
        let state = WizardState::from_config(&Config::default());
        let when = sample_datetime(SAMPLE_HOUR, SAMPLE_MIN, SAMPLE_SEC_EVEN);
        let style = state.to_style("en");
        let pm = render_cropped_preview(&when, &style, 56, 16, 1.0);
        let peak = color_delta_lum(state.color, state.background).max(1);

        let mut plain = String::new();
        render_half_block_row(&mut plain, &pm, 6, ColorMode::Plain, state.background, peak);
        assert_eq!(plain.chars().count(), 56);
        assert!(plain.contains('█') || plain.contains('▓'));

        let mut ansi = String::new();
        render_half_block_row(&mut ansi, &pm, 6, ColorMode::TrueColor, state.background, peak);
        assert!(ansi.contains('▀'));
        assert!(ansi.contains("\x1b[38;2;"));
    }
}
