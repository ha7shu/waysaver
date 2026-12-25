//! Interactive terminal setup wizard (`waysaver setup` / `waysaver configure`).
//!
//! Zero external crates and zero `unsafe`: uses `stty` for raw single-key input
//! (always restored via [`Drop`]), ANSI escape sequences with automatic color
//! fallback, and a cached live preview powered directly by [`clock::render_frame`]
//! using either the inline Kitty graphics protocol (native PNG in Konsole,
//! Kitty, Ghostty, WezTerm) or 2×4 Unicode Braille dots everywhere else.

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
    clock::{self, AmbientMode, ClockFace, ClockStyle, NightHours, SecondsStyle, Theme},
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
const KITTY_IMAGE_ID: u32 = 1;
const KITTY_CHUNK_LEN: usize = 4096;
const KITTY_DELETE_SEQ: &str = "\x1b_Ga=d,d=I,i=1,q=2\x1b\\";

/// Options passed from the `waysaver setup` CLI subcommand.
pub struct SetupOptions {
    pub config_path: Option<PathBuf>,
    pub setup_systemd: bool,
    pub allow_preview: bool,
}

#[derive(Clone, Debug, PartialEq)]
struct WizardState {
    timeout: u64,
    theme: Option<Theme>,
    face: ClockFace,
    color: [u8; 3],
    background: [u8; 3],
    brightness: f32,
    night_dim: Option<f32>,
    night_color: Option<[u8; 3]>,
    night_hours: NightHours,
    ambient: AmbientMode,
    seconds: SecondsStyle,
    flip_seconds_inline: bool,
    twelve_hour: bool,
    date: bool,
    date_format: String,
    battery: bool,
    drift: bool,
    drift_amount: f32,
    scale: f32,
    glow: bool,
    slant: bool,
    pulse_colon: bool,
    fade: bool,
    inhibit_media: bool,
    inhibit_audio: bool,
}

impl WizardState {
    fn from_config(cfg: &Config) -> Self {
        let mut d = ClockStyle::default();
        if let Some(theme) = cfg.theme {
            theme.apply(&mut d);
        }
        Self {
            timeout: cfg.timeout.unwrap_or(DEFAULT_TIMEOUT),
            theme: cfg.theme,
            face: cfg.face.unwrap_or(d.face),
            color: cfg.color.unwrap_or(d.color),
            background: cfg.background.unwrap_or(d.background),
            brightness: cfg.brightness.unwrap_or(d.brightness),
            night_dim: cfg.night_dim.or(d.night_dim),
            night_color: cfg.night_color.or(d.night_color),
            night_hours: cfg.night_hours.unwrap_or(d.night_hours),
            ambient: cfg.ambient.unwrap_or(d.ambient),
            seconds: cfg.seconds.unwrap_or(d.seconds),
            flip_seconds_inline: cfg.flip_seconds_inline.unwrap_or(d.flip_seconds_inline),
            twelve_hour: cfg.twelve_hour.unwrap_or(d.twelve_hour),
            date: cfg.date.unwrap_or(true),
            date_format: cfg
                .date_format
                .clone()
                .unwrap_or_else(|| clock::DEFAULT_DATE_FORMAT.to_string()),
            battery: cfg.battery.unwrap_or(d.show_battery),
            drift: cfg.drift.unwrap_or(d.drift),
            drift_amount: cfg.drift_amount.unwrap_or(d.drift_amount),
            scale: cfg.scale.unwrap_or(d.scale),
            glow: cfg.glow.unwrap_or(d.glow),
            slant: cfg.slant.unwrap_or(d.slant),
            pulse_colon: cfg.pulse_colon.unwrap_or(d.pulse_colon),
            fade: cfg.fade.unwrap_or(d.fade),
            inhibit_media: cfg.inhibit_media.unwrap_or(true),
            inhibit_audio: cfg.inhibit_audio.unwrap_or(true),
        }
    }

    fn with_theme(&self, theme: Option<Theme>) -> Self {
        let Some(preset) = theme else {
            return self.clone();
        };
        let mut d = ClockStyle::default();
        preset.apply(&mut d);
        Self {
            theme: Some(preset),
            face: d.face,
            color: d.color,
            background: d.background,
            brightness: d.brightness,
            night_dim: d.night_dim,
            night_color: d.night_color,
            ambient: d.ambient,
            seconds: d.seconds,
            flip_seconds_inline: d.flip_seconds_inline,
            drift: d.drift,
            glow: d.glow,
            slant: d.slant,
            pulse_colon: d.pulse_colon,
            ..self.clone()
        }
    }

    fn to_config(&self) -> Config {
        Config {
            timeout: Some(self.timeout),
            theme: self.theme,
            face: Some(self.face),
            color: Some(self.color),
            background: Some(self.background),
            brightness: Some(self.brightness),
            night_dim: self.night_dim,
            night_color: self.night_color,
            night_hours: Some(self.night_hours),
            ambient: Some(self.ambient),
            seconds: Some(self.seconds),
            flip_seconds_inline: Some(self.flip_seconds_inline),
            twelve_hour: Some(self.twelve_hour),
            date: Some(self.date),
            date_format: Some(self.date_format.clone()),
            battery: Some(self.battery),
            drift: Some(self.drift),
            drift_amount: Some(self.drift_amount),
            scale: Some(self.scale),
            glow: Some(self.glow),
            slant: Some(self.slant),
            pulse_colon: Some(self.pulse_colon),
            fade: Some(self.fade),
            inhibit_media: Some(self.inhibit_media),
            inhibit_audio: Some(self.inhibit_audio),
        }
    }

    fn to_style(&self, lang: &str) -> ClockStyle {
        ClockStyle {
            face: self.face,
            color: self.color,
            background: self.background,
            brightness: self.brightness,
            night_dim: self.night_dim,
            night_color: self.night_color,
            night_hours: self.night_hours,
            ambient: self.ambient,
            seconds: self.seconds,
            flip_seconds_inline: self.flip_seconds_inline,
            twelve_hour: self.twelve_hour,
            drift: self.drift,
            drift_amount: self.drift_amount,
            scale: self.scale,
            glow: self.glow,
            slant: self.slant,
            pulse_colon: self.pulse_colon,
            fade: self.fade,
            show_battery: self.battery,
            date_format: if self.date { Some(self.date_format.clone()) } else { None },
            lang: lang.to_string(),
            timer_secs: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Theme,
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
        Step::Theme,
        Step::Face,
        Step::Color,
        Step::Background,
        Step::TimeFormat,
        Step::Seconds,
        Step::Date,
        Step::Brightness,
        Step::NightDim,
    ];
    if state.night_dim.is_some() || state.night_color.is_some() {
        steps.push(Step::NightHours);
    }
    steps.extend([Step::Effects, Step::Timeout, Step::Review]);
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
        if term.contains("256color") { Self::Ansi256 } else { Self::Ansi16 }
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PreviewMode {
    /// Full-resolution PNG via inline Kitty graphics protocol (Konsole, Kitty, Ghostty, WezTerm).
    Kitty,
    /// 2×4 Unicode Braille dots — 4× sharper than half-blocks and works in every terminal.
    Braille,
}

impl PreviewMode {
    fn detect(color: ColorMode) -> Self {
        if color == ColorMode::Plain {
            return Self::Braille;
        }
        // Raw APC graphics escapes break inside tmux/screen without passthrough.
        if env::var_os("TMUX").is_some_and(|v| !v.is_empty())
            || env::var_os("STY").is_some_and(|v| !v.is_empty())
        {
            return Self::Braille;
        }
        let has = |var: &str| env::var_os(var).is_some_and(|v| !v.is_empty());
        let term = env::var("TERM").unwrap_or_default().to_ascii_lowercase();
        let prog = env::var("TERM_PROGRAM").unwrap_or_default().to_ascii_lowercase();
        let kitty_env = has("KITTY_WINDOW_ID")
            || has("GHOSTTY_RESOURCES_DIR")
            || has("KONSOLE_VERSION")
            || ["kitty", "ghostty", "wezterm"].iter().any(|t| term.contains(t) || prog.contains(t));
        if kitty_env { Self::Kitty } else { Self::Braille }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PreviewCacheKey {
    face: ClockFace,
    color: [u8; 3],
    background: [u8; 3],
    brightness_bits: u32,
    night_dim_bits: Option<u32>,
    night_color: Option<[u8; 3]>,
    night_hours: NightHours,
    ambient: AmbientMode,
    seconds: SecondsStyle,
    flip_seconds_inline: bool,
    twelve_hour: bool,
    scale_bits: u32,
    glow: bool,
    slant: bool,
    pulse_colon: bool,
    preview_night: bool,
    preview_odd_second: bool,
    inner_w: usize,
    img_rows: usize,
    mode: PreviewMode,
}

impl PreviewCacheKey {
    fn from_state(
        state: &WizardState,
        meta: &ScreenMeta<'_>,
        inner_w: usize,
        img_rows: usize,
        mode: PreviewMode,
    ) -> Self {
        Self {
            face: state.face,
            color: state.color,
            background: state.background,
            brightness_bits: state.brightness.to_bits(),
            night_dim_bits: state.night_dim.map(f32::to_bits),
            night_color: state.night_color,
            night_hours: state.night_hours,
            ambient: state.ambient,
            seconds: state.seconds,
            flip_seconds_inline: state.flip_seconds_inline,
            twelve_hour: state.twelve_hour,
            scale_bits: state.scale.to_bits(),
            glow: state.glow,
            slant: state.slant,
            pulse_colon: state.pulse_colon,
            preview_night: meta.preview_night,
            preview_odd_second: meta.preview_odd_second,
            inner_w,
            img_rows,
            mode,
        }
    }
}

struct PreviewCache {
    entry: Option<(PreviewCacheKey, String)>,
}

impl PreviewCache {
    fn new() -> Self {
        Self { entry: None }
    }

    fn get_or_render(&mut self, key: PreviewCacheKey, build: impl FnOnce() -> String) -> &str {
        if !matches!(&self.entry, Some((k, _)) if k == &key) {
            self.entry = Some((key, build()));
        }
        &self.entry.as_ref().expect("just populated").1
    }
}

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
    let base = if r.max(g).max(b) < 32 {
        30
    } else if r > 180 && g > 180 && b > 180 {
        37
    } else if r >= g && r >= b && g > 100 && b < 100 {
        33
    } else if r >= g && r >= b {
        31
    } else if g >= r && g >= b {
        32
    } else if b >= r && g > 140 {
        36
    } else if r > 110 && b > 140 {
        35
    } else {
        34
    };
    if is_bg { base + 10 } else { base }
}

fn ui_accent(rgb: [u8; 3]) -> [u8; 3] {
    let lum = rgb[0] as u16 * 3 + rgb[1] as u16 * 6 + rgb[2] as u16;
    if lum < 450 { [0xff, 0xb0, 0x00] } else { rgb }
}

/// Guard that places the terminal in raw mode on the alternate screen and
/// always restores the previous state (and clears any Kitty image) on drop.
struct RawTerminal {
    saved_stty: String,
    alt_screen: bool,
    uses_kitty: bool,
}

impl RawTerminal {
    fn enter(uses_kitty: bool) -> Result<Self> {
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

        let mut term = Self { saved_stty, alt_screen: false, uses_kitty };
        term.apply_raw()?;
        let mut stdout = io::stdout();
        write!(stdout, "\x1b[?1049h\x1b[?25l")?;
        stdout.flush()?;
        term.alt_screen = true;
        Ok(term)
    }

    fn apply_raw(&self) -> Result<()> {
        // `min 0 time 1` (100 ms timeout) separates a lone Esc from arrow keys without unsafe/libc.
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
        if self.uses_kitty {
            let _ = stdout.write_all(KITTY_DELETE_SEQ.as_bytes());
        }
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
        write!(stdout, "\n  {}{}{}\x1b[?25h", color.bold(), prompt, color.reset())?;
        stdout.flush()?;

        let mut line = String::new();
        let read_res = io::stdin().read_line(&mut line);

        let _ = write!(stdout, "\x1b[?25l");
        let _ = stdout.flush();
        let _ = self.apply_raw();

        match read_res {
            Ok(0) => Ok(None),
            Ok(_) => {
                let trimmed = line.trim();
                if trimmed.is_empty() { Ok(None) } else { Ok(Some(trimmed.to_string())) }
            }
            Err(e) => Err(e).context("reading input"),
        }
    }
}

impl Drop for RawTerminal {
    fn drop(&mut self) {
        let mut stdout = io::stdout();
        if self.uses_kitty {
            let _ = stdout.write_all(KITTY_DELETE_SEQ.as_bytes());
        }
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
                Some(b'[') | Some(b'O') => match read_byte()? {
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
    badge: &'static str,
}

impl SelectOption {
    fn new(label: impl Into<String>, hint: impl Into<String>) -> Self {
        Self { label: label.into(), hint: hint.into(), swatch: None, badge: "" }
    }

    fn with_swatch(mut self, rgb: [u8; 3]) -> Self {
        self.swatch = Some(rgb);
        self
    }

    fn with_badge(mut self, badge: &'static str) -> Self {
        self.badge = badge;
        self
    }

    fn current_if(mut self, is_current: bool) -> Self {
        if is_current {
            self.badge = "current";
        }
        self
    }
}

enum SelectOutcome {
    Picked(usize),
    Back,
    Restart,
    Quit,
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

impl<'a> ScreenMeta<'a> {
    fn new(
        step_num: usize,
        total_steps: usize,
        title: &'a str,
        subtitle: &'a str,
        preview_label: &'a str,
    ) -> Self {
        Self {
            step_num,
            total_steps,
            title,
            subtitle,
            preview_label,
            preview_night: false,
            preview_odd_second: false,
            extra_chrome_rows: 0,
        }
    }

    fn night(mut self) -> Self {
        self.preview_night = true;
        self
    }

    fn odd_second(mut self, odd: bool) -> Self {
        self.preview_odd_second = odd;
        self
    }

    fn extra_chrome(mut self, rows: usize) -> Self {
        self.extra_chrome_rows = rows;
        self
    }
}

struct WizardCtx {
    term: RawTerminal,
    color: ColorMode,
    preview_mode: PreviewMode,
    preview_cache: PreviewCache,
    lang: String,
    detected_battery: Option<String>,
    config_path: PathBuf,
    config_existed: bool,
    config_warning: Option<String>,
    allow_preview: bool,
    wayland_available: bool,
    notice: Option<String>,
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

    let color = ColorMode::detect();
    let preview_mode = PreviewMode::detect(color);
    let mut ctx = WizardCtx {
        term: RawTerminal::enter(preview_mode == PreviewMode::Kitty)?,
        color,
        preview_mode,
        preview_cache: PreviewCache::new(),
        lang: locale::system_lang(),
        detected_battery: battery::read().map(|b| b.label()),
        config_path,
        config_existed,
        config_warning,
        allow_preview: opts.allow_preview,
        wayland_available: env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()),
        notice: None,
    };

    let mut step = Step::Theme;
    let saved_state = loop {
        let steps = active_steps(&state);
        let idx = steps.iter().position(|&s| s == step).unwrap_or(0);
        let (num, total) = (idx + 1, steps.len());

        let res = match step {
            Step::Theme => step_theme(&mut ctx, &mut state, num, total)?,
            Step::Face => step_face(&mut ctx, &mut state, num, total)?,
            Step::Color => step_color(&mut ctx, &mut state, num, total)?,
            Step::Background => step_background(&mut ctx, &mut state, num, total)?,
            Step::TimeFormat => step_time_format(&mut ctx, &mut state, num, total)?,
            Step::Seconds => step_seconds(&mut ctx, &mut state, num, total)?,
            Step::Date => step_date(&mut ctx, &mut state, num, total)?,
            Step::Brightness => step_brightness(&mut ctx, &mut state, num, total)?,
            Step::NightDim => step_night_dim(&mut ctx, &mut state, num, total)?,
            Step::NightHours => step_night_hours(&mut ctx, &mut state, num, total)?,
            Step::Effects => step_effects(&mut ctx, &mut state, num, total)?,
            Step::Timeout => step_timeout(&mut ctx, &mut state, num, total)?,
            Step::Review => step_review(&mut ctx, &mut state, num, total)?,
        };

        ctx.notice = None;
        match res {
            StepResult::Next => {
                let updated = active_steps(&state);
                let cur = updated.iter().position(|&s| s == step).unwrap_or(idx);
                if cur + 1 < updated.len() {
                    step = updated[cur + 1];
                }
            }
            StepResult::Back if idx > 0 => step = steps[idx - 1],
            StepResult::Back => {}
            StepResult::Restart => {
                state = initial_state.clone();
                step = Step::Theme;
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

    let backup = config::write_to(&ctx.config_path, &saved_state.to_config())?;
    let systemd_status = if opts.setup_systemd {
        step_systemd(&mut ctx, &saved_state)?
    } else {
        SystemdStatus::Skipped
    };

    let config_path = ctx.config_path.clone();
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

enum PresetOutcome<T> {
    Preset(usize),
    Keep,
    Custom(T),
    Nav(StepResult),
}

/// Shared driver for preset lists with optional "Keep current" and trailing "Custom..." prompt.
#[allow(clippy::too_many_arguments)]
fn run_preset_step<T>(
    ctx: &mut WizardCtx,
    meta: &ScreenMeta<'_>,
    options: &[SelectOption],
    mut cursor: usize,
    has_keep: bool,
    custom_prompt: &str,
    parse_custom: impl Fn(&str) -> std::result::Result<T, String>,
    preview_fn: impl Fn(usize) -> WizardState,
) -> Result<PresetOutcome<T>> {
    let custom_idx = options.len() - 1;
    let keep_idx = has_keep.then(|| custom_idx - 1);
    let preset_count = keep_idx.unwrap_or(custom_idx);
    loop {
        match run_select(ctx, meta, options, &mut cursor, &preview_fn)? {
            SelectOutcome::Picked(i) if i < preset_count => return Ok(PresetOutcome::Preset(i)),
            SelectOutcome::Picked(i) if keep_idx == Some(i) => return Ok(PresetOutcome::Keep),
            SelectOutcome::Picked(_) => {
                if let Some(val) = prompt_validated(ctx, custom_prompt, &parse_custom)? {
                    return Ok(PresetOutcome::Custom(val));
                }
            }
            SelectOutcome::Back => return Ok(PresetOutcome::Nav(StepResult::Back)),
            SelectOutcome::Restart => return Ok(PresetOutcome::Nav(StepResult::Restart)),
            SelectOutcome::Quit => return Ok(PresetOutcome::Nav(StepResult::Quit)),
        }
    }
}

fn step_theme(
    ctx: &mut WizardCtx,
    state: &mut WizardState,
    num: usize,
    total: usize,
) -> Result<StepResult> {
    let choices: [Option<Theme>; 7] = [
        None,
        Some(Theme::RetroAmber),
        Some(Theme::Braun),
        Some(Theme::Airport),
        Some(Theme::MinimalIce),
        Some(Theme::Phosphor),
        Some(Theme::Nightstand),
    ];
    let mut cursor = choices.iter().position(|&t| t == state.theme).unwrap_or(0);
    let options = vec![
        SelectOption::new("Keep current / custom", "Keep existing look and tweak step by step")
            .current_if(state.theme.is_none()),
        SelectOption::new("Retro Amber", "Amber seven-segment digits with glow and seconds bar")
            .with_swatch([0xff, 0xb0, 0x00])
            .current_if(state.theme == Some(Theme::RetroAmber)),
        SelectOption::new("Braun", "Clean white analog dial on deep charcoal")
            .with_swatch([0xf2, 0xf2, 0xf2])
            .current_if(state.theme == Some(Theme::Braun)),
        SelectOption::new("Airport", "Split-flap amber cards with inline seconds beside minutes")
            .with_swatch([0xff, 0xb0, 0x00])
            .current_if(state.theme == Some(Theme::Airport)),
        SelectOption::new("Minimal Ice", "Cool sky-blue minimal typography on pure black")
            .with_swatch([0x7d, 0xd3, 0xfc])
            .current_if(state.theme == Some(Theme::MinimalIce)),
        SelectOption::new("Phosphor", "Terminal green seven-segment digits with seconds readout")
            .with_swatch([0x39, 0xff, 0x88])
            .current_if(state.theme == Some(Theme::Phosphor)),
        SelectOption::new("Nightstand", "Ultra-dim red analog dial with red night tint")
            .with_swatch([0xff, 0x45, 0x3a])
            .current_if(state.theme == Some(Theme::Nightstand)),
    ];
    let meta = ScreenMeta::new(
        num,
        total,
        "Start from a theme preset?",
        "Presets seed the steps below — you can still customize every detail.",
        "theme",
    );
    match run_select(ctx, &meta, &options, &mut cursor, |sel| state.with_theme(choices[sel]))? {
        SelectOutcome::Picked(i) => {
            if let Some(preset) = choices[i] {
                *state = state.with_theme(Some(preset));
            }
            Ok(StepResult::Next)
        }
        SelectOutcome::Back => Ok(StepResult::Back),
        SelectOutcome::Restart => Ok(StepResult::Restart),
        SelectOutcome::Quit => Ok(StepResult::Quit),
    }
}

fn step_face(
    ctx: &mut WizardCtx,
    state: &mut WizardState,
    num: usize,
    total: usize,
) -> Result<StepResult> {
    let choices = [ClockFace::SevenSeg, ClockFace::Minimal, ClockFace::Analog, ClockFace::Flip];
    let mut cursor = choices.iter().position(|&f| f == state.face).unwrap_or(0);
    let options = vec![
        SelectOption::new("Seven-segment", "Classic vector digits with optional glow and slant")
            .with_badge(if state.face == ClockFace::SevenSeg { "current" } else { "default" }),
        SelectOption::new("Minimal", "Large clean typography using the embedded font")
            .current_if(state.face == ClockFace::Minimal),
        SelectOption::new("Analog", "Minimal vector watch dial with smooth hands")
            .current_if(state.face == ClockFace::Analog),
        SelectOption::new("Flip", "Mid-century split-flap cards with center hinge")
            .current_if(state.face == ClockFace::Flip),
    ];
    let meta = ScreenMeta::new(
        num,
        total,
        "Choose a clock face",
        "Move with arrow keys to preview each face live.",
        "face",
    );
    match run_select(ctx, &meta, &options, &mut cursor, |sel| WizardState {
        face: choices[sel],
        ..state.clone()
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

struct ColorStepSpec<'a> {
    presets: &'a [(&'a str, [u8; 3], &'a str)],
    title: &'a str,
    subtitle: &'a str,
    preview_label: &'a str,
    prompt: &'a str,
    is_bg: bool,
}

fn step_color_preset(
    ctx: &mut WizardCtx,
    state: &mut WizardState,
    num: usize,
    total: usize,
    spec: &ColorStepSpec<'_>,
) -> Result<StepResult> {
    let current = if spec.is_bg { state.background } else { state.color };
    let matched = spec.presets.iter().position(|&(_, rgb, _)| rgb == current);
    let cursor = matched.unwrap_or(spec.presets.len());
    let mut options: Vec<SelectOption> = spec
        .presets
        .iter()
        .enumerate()
        .map(|(i, &(name, rgb, desc))| {
            SelectOption::new(name, desc).with_swatch(rgb).current_if(matched == Some(i))
        })
        .collect();
    let has_keep = matched.is_none();
    if has_keep {
        options.push(
            SelectOption::new(
                format!("Keep current ({})", clock::format_hex(current)),
                "Keep the existing custom color",
            )
            .with_swatch(current)
            .current_if(true),
        );
    }
    options.push(
        SelectOption::new("Custom hex color", "Enter any #rrggbb value").with_swatch(current),
    );

    let meta = ScreenMeta::new(num, total, spec.title, spec.subtitle, spec.preview_label);
    let base = state.clone();
    match run_preset_step(
        ctx,
        &meta,
        &options,
        cursor,
        has_keep,
        spec.prompt,
        clock::parse_color,
        |sel| {
            let mut p = base.clone();
            if sel < spec.presets.len() {
                if spec.is_bg {
                    p.background = spec.presets[sel].1;
                } else {
                    p.color = spec.presets[sel].1;
                }
            }
            p
        },
    )? {
        PresetOutcome::Preset(i) => {
            if spec.is_bg {
                state.background = spec.presets[i].1;
            } else {
                state.color = spec.presets[i].1;
            }
            Ok(StepResult::Next)
        }
        PresetOutcome::Keep => Ok(StepResult::Next),
        PresetOutcome::Custom(rgb) => {
            if spec.is_bg {
                state.background = rgb;
            } else {
                state.color = rgb;
            }
            Ok(StepResult::Next)
        }
        PresetOutcome::Nav(res) => Ok(res),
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
    step_color_preset(
        ctx,
        state,
        num,
        total,
        &ColorStepSpec {
            presets: &PRESETS,
            title: "Choose an accent color",
            subtitle: "Sets the color of the clock digits, seconds bar, and labels.",
            preview_label: "color",
            prompt: "Accent color (name or #rrggbb, Enter to go back): ",
            is_bg: false,
        },
    )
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
    step_color_preset(
        ctx,
        state,
        num,
        total,
        &ColorStepSpec {
            presets: &PRESETS,
            title: "Choose a background color",
            subtitle: "Pure black is recommended for OLED panels.",
            preview_label: "background",
            prompt: "Background color (name or #rrggbb, Enter to go back): ",
            is_bg: true,
        },
    )
}

fn step_time_format(
    ctx: &mut WizardCtx,
    state: &mut WizardState,
    num: usize,
    total: usize,
) -> Result<StepResult> {
    let mut cursor = usize::from(state.twelve_hour);
    let options = vec![
        SelectOption::new("24-hour", "Example: 21:47").current_if(!state.twelve_hour),
        SelectOption::new("12-hour", "Example: 9:47 PM").current_if(state.twelve_hour),
    ];
    let meta = ScreenMeta::new(
        num,
        total,
        "Choose a time format",
        "12-hour mode adds an AM / PM label above the minutes.",
        "format",
    );
    match run_select(ctx, &meta, &options, &mut cursor, |sel| WizardState {
        twelve_hour: sel == 1,
        ..state.clone()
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
    let mut choices = vec![
        (SecondsStyle::Bar, false, "Progress bar", "Smooth sweeping bar below the clock"),
        (SecondsStyle::Digits, false, "Digits", "Smaller seconds readout under the clock"),
    ];
    if state.face == ClockFace::Flip {
        choices.push((
            SecondsStyle::Flip,
            false,
            "Flip card (below)",
            "Miniature animated split-flap card under the clock",
        ));
        choices.push((
            SecondsStyle::Flip,
            true,
            "Flip card (beside minutes)",
            "Compact split-flap seconds card aligned right of minutes",
        ));
    } else {
        choices.push((
            SecondsStyle::Flip,
            false,
            "Flip card",
            "Miniature animated split-flap seconds card",
        ));
    }
    choices.push((SecondsStyle::Off, false, "Off", "Show hours and minutes only"));

    let matched = choices.iter().position(|&(s, inline, _, _)| {
        s == state.seconds
            && (s != SecondsStyle::Flip
                || state.face != ClockFace::Flip
                || inline == state.flip_seconds_inline)
    });
    let mut cursor = matched.unwrap_or(0);
    let options: Vec<SelectOption> = choices
        .iter()
        .enumerate()
        .map(|(i, &(_, _, label, hint))| {
            SelectOption::new(label, hint).current_if(matched == Some(i))
        })
        .collect();
    let meta = ScreenMeta::new(
        num,
        total,
        "How should seconds be displayed?",
        "The preview is paused at :42 so you can compare each style.",
        "seconds",
    );
    match run_select(ctx, &meta, &options, &mut cursor, |sel| {
        let (seconds, inline, _, _) = choices[sel];
        WizardState {
            seconds,
            flip_seconds_inline: if state.face == ClockFace::Flip {
                inline
            } else {
                state.flip_seconds_inline
            },
            ..state.clone()
        }
    })? {
        SelectOutcome::Picked(i) => {
            let (seconds, inline, _, _) = choices[i];
            state.seconds = seconds;
            if state.face == ClockFace::Flip {
                state.flip_seconds_inline = inline;
            }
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
    let cursor = matched.unwrap_or(PRESETS.len() + 1);
    let mut options: Vec<SelectOption> = PRESETS
        .iter()
        .enumerate()
        .map(|(i, &(label, fmt))| {
            SelectOption::new(label, locale::format_date(&sample, fmt, &ctx.lang))
                .current_if(matched == Some(i))
        })
        .collect();
    options.push(SelectOption::new("Hidden", "Do not show a date line").current_if(!state.date));
    let is_custom = state.date && matched.is_none();
    if is_custom {
        options.push(
            SelectOption::new(
                format!("Keep current ({})", state.date_format),
                locale::format_date(&sample, &state.date_format, &ctx.lang),
            )
            .current_if(true),
        );
    }
    options.push(SelectOption::new("Custom strftime pattern", "e.g. %a %d/%m/%Y"));

    let meta = ScreenMeta::new(
        num,
        total,
        "Choose a date format",
        "Weekday and month names automatically follow your system locale.",
        "date",
    );
    let base = state.clone();
    match run_preset_step(
        ctx,
        &meta,
        &options,
        cursor,
        is_custom,
        "strftime pattern (Enter to go back): ",
        clock::validate_date_format,
        |sel| {
            let mut p = base.clone();
            if sel < PRESETS.len() {
                p.date = true;
                p.date_format = PRESETS[sel].1.to_string();
            } else if sel == PRESETS.len() {
                p.date = false;
            }
            p
        },
    )? {
        PresetOutcome::Preset(i) => {
            if i < PRESETS.len() {
                state.date = true;
                state.date_format = PRESETS[i].1.to_string();
            } else {
                state.date = false;
            }
            Ok(StepResult::Next)
        }
        PresetOutcome::Keep => Ok(StepResult::Next),
        PresetOutcome::Custom(fmt) => {
            state.date = true;
            state.date_format = fmt;
            Ok(StepResult::Next)
        }
        PresetOutcome::Nav(res) => Ok(res),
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
    let cursor = matched.unwrap_or(PRESETS.len());
    let mut options: Vec<SelectOption> = PRESETS
        .iter()
        .enumerate()
        .map(|(i, &(label, _, desc))| SelectOption::new(label, desc).current_if(matched == Some(i)))
        .collect();
    let has_keep = matched.is_none();
    if has_keep {
        options.push(
            SelectOption::new(
                format!("Keep current ({:.0}%)", state.brightness * 100.0),
                "Keep the existing custom brightness",
            )
            .current_if(true),
        );
    }
    options.push(SelectOption::new("Custom brightness", "Any value from 0.05 to 1.0"));

    let meta = ScreenMeta::new(
        num,
        total,
        "Choose overall brightness",
        "Dims the clock smoothly toward your background color.",
        "brightness",
    );
    let base = state.clone();
    match run_preset_step(
        ctx,
        &meta,
        &options,
        cursor,
        has_keep,
        "Brightness multiplier 0.05..=1.0 (Enter to go back): ",
        clock::parse_brightness,
        |sel| {
            if sel < PRESETS.len() {
                WizardState { brightness: PRESETS[sel].1, ..base.clone() }
            } else {
                base.clone()
            }
        },
    )? {
        PresetOutcome::Preset(i) => {
            state.brightness = PRESETS[i].1;
            Ok(StepResult::Next)
        }
        PresetOutcome::Keep => Ok(StepResult::Next),
        PresetOutcome::Custom(v) => {
            state.brightness = v;
            Ok(StepResult::Next)
        }
        PresetOutcome::Nav(res) => Ok(res),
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
    let cursor = matched.unwrap_or(PRESETS.len());
    let mut options: Vec<SelectOption> = PRESETS
        .iter()
        .enumerate()
        .map(|(i, &(label, _, desc))| SelectOption::new(label, desc).current_if(matched == Some(i)))
        .collect();
    let has_keep = matched.is_none();
    if has_keep {
        options.push(
            SelectOption::new(
                format!("Keep current ({:.0}% at night)", state.night_dim.unwrap_or(0.35) * 100.0),
                "Keep the existing custom night multiplier",
            )
            .current_if(true),
        );
    }
    options.push(SelectOption::new("Custom night multiplier", "Any value from 0.05 to 1.0"));

    let meta = ScreenMeta::new(
        num,
        total,
        "Enable automatic night-time dimming?",
        "Preview simulates local night hours so you can see the effect.",
        "night dim",
    )
    .night();
    let base = state.clone();
    match run_preset_step(
        ctx,
        &meta,
        &options,
        cursor,
        has_keep,
        "Night dimming multiplier 0.05..=1.0 (Enter to go back): ",
        clock::parse_brightness,
        |sel| {
            if sel < PRESETS.len() {
                WizardState { night_dim: PRESETS[sel].1, ..base.clone() }
            } else {
                base.clone()
            }
        },
    )? {
        PresetOutcome::Preset(i) => {
            state.night_dim = PRESETS[i].1;
            Ok(StepResult::Next)
        }
        PresetOutcome::Keep => Ok(StepResult::Next),
        PresetOutcome::Custom(v) => {
            state.night_dim = Some(v);
            Ok(StepResult::Next)
        }
        PresetOutcome::Nav(res) => Ok(res),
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
    let cursor = matched.unwrap_or(PRESETS.len());
    let mut options: Vec<SelectOption> = PRESETS
        .iter()
        .enumerate()
        .map(|(i, &(window, desc))| SelectOption::new(window, desc).current_if(matched == Some(i)))
        .collect();
    let has_keep = matched.is_none();
    if has_keep {
        options.push(
            SelectOption::new(
                format!("Keep current ({current})"),
                "Keep the existing custom night window",
            )
            .current_if(true),
        );
    }
    options.push(SelectOption::new("Custom window", "Local 24-hour range as HH:MM-HH:MM"));

    let meta = ScreenMeta::new(
        num,
        total,
        "When should night dimming apply?",
        "Ranges crossing midnight (like 22:00-07:00) work automatically.",
        "night hours",
    )
    .night();
    let base = state.clone();
    match run_preset_step(
        ctx,
        &meta,
        &options,
        cursor,
        has_keep,
        "Night hours as HH:MM-HH:MM (Enter to go back): ",
        clock::parse_night_hours,
        |sel| {
            let mut p = base.clone();
            if sel < PRESETS.len() {
                if let Ok(nh) = clock::parse_night_hours(PRESETS[sel].0) {
                    p.night_hours = nh;
                }
            }
            p
        },
    )? {
        PresetOutcome::Preset(i) => {
            state.night_hours = clock::parse_night_hours(PRESETS[i].0).expect("valid preset");
            Ok(StepResult::Next)
        }
        PresetOutcome::Keep => Ok(StepResult::Next),
        PresetOutcome::Custom(nh) => {
            state.night_hours = nh;
            Ok(StepResult::Next)
        }
        PresetOutcome::Nav(res) => Ok(res),
    }
}

#[derive(Clone, Copy)]
enum EffectKey {
    Glow,
    Slant,
    PulseColon,
    Stars,
    NightRed,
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
        keys.extend([EffectKey::Glow, EffectKey::Slant]);
    }
    if matches!(state.face, ClockFace::SevenSeg | ClockFace::Minimal) {
        keys.push(EffectKey::PulseColon);
    }
    keys.push(EffectKey::Stars);
    if state.night_dim.is_some() || state.night_color.is_some() {
        keys.push(EffectKey::NightRed);
    }
    keys.extend([EffectKey::Fade, EffectKey::Drift, EffectKey::Battery]);

    let battery_hint = match &ctx.detected_battery {
        Some(label) => format!("Detected battery: {label}"),
        None => "No system battery detected (ignored on desktops)".to_string(),
    };
    let mut cursor = 0usize;

    loop {
        let items: Vec<(&str, &str, bool)> = keys
            .iter()
            .map(|&k| match k {
                EffectKey::Glow => {
                    ("Soft glow", "Subtle halo around lit seven-segment digits", state.glow)
                }
                EffectKey::Slant => {
                    ("Slanted digits", "Slightly italicised seven-segment style", state.slant)
                }
                EffectKey::PulseColon => (
                    "Pulse colon every second",
                    "Dim the colon on odd seconds (preview shows :43)",
                    state.pulse_colon,
                ),
                EffectKey::Stars => (
                    "Ambient starfield",
                    "Subtle OLED-safe twinkling stars (nearly all pixels stay off)",
                    state.ambient == AmbientMode::Stars,
                ),
                EffectKey::NightRed => (
                    "Night colour tint",
                    "Shift to night red (#ff3b30) during night hours",
                    state.night_color.is_some(),
                ),
                EffectKey::Fade => {
                    ("Smooth fade-in", "Gently fades in when the screensaver opens", state.fade)
                }
                EffectKey::Drift => (
                    "Slow OLED drift",
                    "Periodically fades out and shifts position to prevent burn-in",
                    state.drift,
                ),
                EffectKey::Battery => ("Show laptop battery", battery_hint.as_str(), state.battery),
            })
            .collect();

        let mut meta = ScreenMeta::new(
            num,
            total,
            "Fine-tune visual polish",
            "Space or 1-9 to toggle options · Enter to continue.",
            "effects",
        )
        .odd_second(matches!(keys[cursor], EffectKey::PulseColon));
        if matches!(keys[cursor], EffectKey::NightRed) {
            meta = meta.night();
        }

        render_screen(ctx, &meta, state, |out, accent, color| {
            for (i, &(label, hint, on)) in items.iter().enumerate() {
                let active = i == cursor;
                let ptr = if active {
                    format!("{}❯{}", color.fg(accent), color.reset())
                } else {
                    " ".to_string()
                };
                let mark = if on {
                    format!("{}[✓]{}", color.fg(accent), color.reset())
                } else {
                    format!("{}[ ]{}", color.dim(), color.reset())
                };
                let style = if active { color.bold() } else { "" };
                let _ = writeln!(
                    out,
                    "  {ptr} {}{}{} {mark} {style}{label}{}  {}{hint}{}",
                    color.dim(),
                    i + 1,
                    color.reset(),
                    color.reset(),
                    color.dim(),
                    color.reset(),
                );
            }
            let _ = write!(
                out,
                "\n  {}↑/↓ move · Space/1-{} toggle · Enter continue · b back · r restart · q quit{}\n",
                color.dim(),
                items.len(),
                color.reset()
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
        EffectKey::Stars => {
            state.ambient = if state.ambient == AmbientMode::Stars {
                AmbientMode::None
            } else {
                AmbientMode::Stars
            };
        }
        EffectKey::NightRed => {
            state.night_color =
                if state.night_color.is_some() { None } else { Some([0xff, 0x3b, 0x30]) };
        }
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
    let cursor = matched.unwrap_or(PRESETS.len());
    let mut options: Vec<SelectOption> = PRESETS
        .iter()
        .enumerate()
        .map(|(i, &(label, _, desc))| SelectOption::new(label, desc).current_if(matched == Some(i)))
        .collect();
    let has_keep = matched.is_none();
    if has_keep {
        options.push(
            SelectOption::new(
                format!("Keep current ({})", format_timeout(state.timeout)),
                "Keep the existing custom timeout",
            )
            .current_if(true),
        );
    }
    options.push(SelectOption::new("Custom timeout", "Enter seconds of inactivity"));

    let meta = ScreenMeta::new(
        num,
        total,
        "Start the screensaver after how long idle?",
        "Used by `waysaver daemon`. Set your lock timer longer if you also lock.",
        "timeout",
    );
    let base = state.clone();
    match run_preset_step(
        ctx,
        &meta,
        &options,
        cursor,
        has_keep,
        "Idle timeout in seconds (Enter to go back): ",
        parse_custom_timeout,
        |_| base.clone(),
    )? {
        PresetOutcome::Preset(i) => {
            state.timeout = PRESETS[i].1;
            Ok(StepResult::Next)
        }
        PresetOutcome::Keep => Ok(StepResult::Next),
        PresetOutcome::Custom(secs) => {
            state.timeout = secs;
            Ok(StepResult::Next)
        }
        PresetOutcome::Nav(res) => Ok(res),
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

fn step_review(
    ctx: &mut WizardCtx,
    state: &mut WizardState,
    num: usize,
    total: usize,
) -> Result<StepResult> {
    let mut actions: Vec<(&str, &str, ReviewAction)> = vec![(
        "Save configuration",
        if ctx.config_existed {
            "Updates config.toml (backs up existing file to .bak)"
        } else {
            "Writes your new config.toml"
        },
        ReviewAction::Save,
    )];
    if ctx.allow_preview && ctx.wayland_available {
        actions.push((
            "Preview full-screen now",
            "Opens waysaver on your monitor (press any key to return)",
            ReviewAction::Preview,
        ));
    }
    actions.extend([
        ("Go back and tweak", "Return to the previous step", ReviewAction::Back),
        ("Start over", "Reset wizard choices and begin at step 1", ReviewAction::Restart),
        ("Quit without saving", "Exit and leave files unchanged", ReviewAction::Quit),
    ]);

    let summary_lines = build_summary_lines(state, &ctx.config_path);
    let meta = ScreenMeta::new(
        num,
        total,
        "Review your setup",
        "Everything is ready to save.",
        "final preview",
    )
    .extra_chrome(summary_lines.len() + 1);
    let mut cursor = 0usize;

    loop {
        render_screen(ctx, &meta, state, |out, accent, color| {
            for line in &summary_lines {
                let _ = writeln!(out, "  {}{line}{}", color.dim(), color.reset());
            }
            out.push('\n');
            for (i, &(label, hint, _)) in actions.iter().enumerate() {
                draw_option_row(
                    out,
                    color,
                    accent,
                    i,
                    i == cursor,
                    &SelectOption::new(label, hint),
                );
            }
            let _ = write!(
                out,
                "\n  {}↑/↓ move · 1-{} jump · Enter select · b back · r restart · q quit{}\n",
                color.dim(),
                actions.len(),
                color.reset()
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
                if let Err(e) = ctx.term.with_normal_screen(|| saver::run(style)) {
                    ctx.notice = Some(format!("Full-screen preview failed: {e:#}"));
                }
            }
            ReviewAction::Back => return Ok(StepResult::Back),
            ReviewAction::Restart => return Ok(StepResult::Restart),
            ReviewAction::Quit => return Ok(StepResult::Quit),
        }
    }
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
    let Some(unit_path) = systemd_unit_path() else {
        return Ok(SystemdStatus::Unavailable);
    };
    let exe = env::current_exe().context("resolving waysaver executable path")?;
    let options = vec![
        SelectOption::new(
            if unit_path.exists() {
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
    let meta = ScreenMeta::new(
        1,
        1,
        "Config saved! Set up the systemd user service?",
        "Runs `waysaver daemon` automatically when you log in.",
        "saved",
    );
    let mut cursor = 0usize;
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
    config::default_path()
        .and_then(|p| p.parent().and_then(Path::parent).map(Path::to_path_buf))
        .map(|root| root.join("systemd/user/waysaver.service"))
}

fn systemd_unit_content(exe: &Path) -> String {
    let escaped =
        exe.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%");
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
    env::var_os("PATH")
        .is_some_and(|path| env::split_paths(&path).any(|dir| dir.join(name).is_file()))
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
        render_screen(ctx, meta, &preview_state, |out, accent, color| {
            for (i, opt) in options.iter().enumerate() {
                draw_option_row(out, color, accent, i, i == *cursor, opt);
            }
            let _ = write!(
                out,
                "\n  {}↑/↓ move · 1-{} jump · Enter select · b back · r restart · q quit{}\n",
                color.dim(),
                options.len(),
                color.reset()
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
        Some(rgb) if color != ColorMode::Plain => format!(" {}██{} ", color.fg(rgb), color.reset()),
        _ => " ".to_string(),
    };
    let label_style = if active { color.bold() } else { "" };
    let badge = if opt.badge.is_empty() {
        String::new()
    } else {
        format!(" {}[{}]{}", color.fg(accent), opt.badge, color.reset())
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
    ctx: &mut WizardCtx,
    meta: &ScreenMeta<'_>,
    preview_state: &WizardState,
    body: impl FnOnce(&mut String, [u8; 3], ColorMode),
) -> Result<()> {
    let (rows, cols) = ctx.term.size();
    let color = ctx.color;
    let accent = ui_accent(preview_state.color);
    let mut out = String::with_capacity(8192);
    if ctx.preview_mode == PreviewMode::Kitty {
        out.push_str(KITTY_DELETE_SEQ);
    }
    out.push_str("\x1b[H\x1b[2J");

    let bar_w = 24usize.min(cols.saturating_sub(28)).max(8);
    let filled = (meta.step_num * bar_w) / meta.total_steps.max(1);
    let _ = write!(
        out,
        "\n  {}{}waysaver setup{}   {}Step {} of {}{}   {}{}{}{}{}{}\n\n",
        color.bold(),
        color.fg(accent),
        color.reset(),
        color.dim(),
        meta.step_num,
        meta.total_steps,
        color.reset(),
        color.fg(accent),
        "━".repeat(filled),
        color.reset(),
        color.dim(),
        "─".repeat(bar_w.saturating_sub(filled)),
        color.reset(),
    );

    if let Some(warn) = &ctx.config_warning {
        let _ = write!(out, "  {}! {warn}{}\n\n", color.fg([0xff, 0xb0, 0x00]), color.reset());
    }
    if let Some(note) = &ctx.notice {
        let _ = write!(out, "  {}{note}{}\n\n", color.fg(accent), color.reset());
    }

    render_preview_box(&mut out, ctx, preview_state, meta, rows, cols);
    out.push('\n');

    let _ = writeln!(out, "  {}{}{}", color.bold(), meta.title, color.reset());
    let _ = write!(out, "  {}{}{}\n\n", color.dim(), meta.subtitle, color.reset());

    body(&mut out, accent, color);

    let mut stdout = io::stdout();
    stdout.write_all(out.as_bytes())?;
    stdout.flush()?;
    Ok(())
}

fn render_preview_box(
    out: &mut String,
    ctx: &mut WizardCtx,
    state: &WizardState,
    meta: &ScreenMeta<'_>,
    rows: usize,
    cols: usize,
) {
    let color = ctx.color;
    let sec = if meta.preview_odd_second { SAMPLE_SEC_ODD } else { SAMPLE_SEC_EVEN };
    let when = if meta.preview_night && (state.night_dim.is_some() || state.night_color.is_some()) {
        let start = state.night_hours.start_min;
        sample_datetime((start / 60) as u32, (start % 60) as u32, sec)
    } else {
        sample_datetime(SAMPLE_HOUR, SAMPLE_MIN, sec)
    };

    let face_name = if state.face == ClockFace::Flip
        && state.seconds == SecondsStyle::Flip
        && state.flip_seconds_inline
    {
        "flip (inline sec)"
    } else {
        state.face.as_str()
    };
    let dim_note = match (meta.preview_night, state.night_dim) {
        (true, Some(nd)) => format!("night dim {:.0}%", nd * 100.0),
        _ => format!("{:.0}%", state.brightness * 100.0),
    };
    let ambient_tag = if state.ambient == AmbientMode::Stars { " · stars" } else { "" };
    let display_color =
        if meta.preview_night { state.night_color.unwrap_or(state.color) } else { state.color };
    let time_tag = if state.twelve_hour {
        when.format("%-I:%M:%S %p").to_string()
    } else {
        when.format("%H:%M:%S").to_string()
    };
    let title = format!(
        " {} · {time_tag} · {face_name} · {} · {dim_note}{ambient_tag} ",
        meta.preview_label,
        clock::format_color(display_color),
    );

    let extra_footer = usize::from(state.date) + usize::from(state.battery);
    let reserved = 17 + extra_footer + meta.extra_chrome_rows;
    let img_rows = rows.saturating_sub(reserved).min(9);

    if cols < 48 || img_rows < 4 {
        let _ = writeln!(out, "  {}[preview:{title}]{}", color.dim(), color.reset());
        return;
    }

    let inner_w = (img_rows * 8).clamp(44, 64).min(cols.saturating_sub(6));
    let top_dash = inner_w.saturating_sub(title.chars().count() + 1);
    let _ = writeln!(
        out,
        "  {}╭─{}{}{}{}╮{}",
        color.dim(),
        color.reset(),
        title,
        color.dim(),
        "─".repeat(top_dash),
        color.reset(),
    );

    let effective_mult = match (meta.preview_night, state.night_dim) {
        (true, Some(nd)) => state.brightness * nd,
        _ => state.brightness,
    };
    let bg_code = color.bg(state.background);
    let lang = ctx.lang.clone();
    let mode = ctx.preview_mode;
    let key = PreviewCacheKey::from_state(state, meta, inner_w, img_rows, mode);
    let rendered = ctx.preview_cache.get_or_render(key, || {
        let mut preview_style = state.to_style(&lang);
        preview_style.drift = false;
        preview_style.ambient = AmbientMode::None;
        preview_style.date_format = None;
        preview_style.show_battery = false;

        if mode == PreviewMode::Kitty {
            let (pw, ph) = (((inner_w * 10) as u32).min(640), ((img_rows * 20) as u32).min(200));
            let pm = render_cropped_preview(&when, &preview_style, pw, ph, effective_mult, true);
            if let Ok(png) = pm.encode_png() {
                return build_kitty_preview_body(&png, inner_w, img_rows, color, &bg_code);
            }
        }
        let (pw, ph) = ((inner_w * 2) as u32, (img_rows * 4) as u32);
        let pm = render_cropped_preview(&when, &preview_style, pw, ph, effective_mult, false);
        build_braille_preview_body(&pm, inner_w, color, state.background, &bg_code, effective_mult)
    });
    out.push_str(rendered);

    let label_rgb = blend_rgb(state.background, display_color, effective_mult * 0.72);
    if state.date {
        let date_text = locale::format_date(&when, &state.date_format, &ctx.lang);
        draw_centered_preview_line(out, &date_text, inner_w, label_rgb, color, &bg_code);
    }
    if state.battery {
        let bat_text = ctx.detected_battery.as_deref().unwrap_or(SAMPLE_BATTERY_LABEL);
        let bat_rgb = blend_rgb(state.background, display_color, effective_mult * 0.55);
        draw_centered_preview_line(out, bat_text, inner_w, bat_rgb, color, &bg_code);
    }

    let _ = writeln!(out, "  {}╰{}╯{}", color.dim(), "─".repeat(inner_w), color.reset());
}

fn build_kitty_preview_body(
    png: &[u8],
    inner_w: usize,
    img_rows: usize,
    color: ColorMode,
    bg_code: &str,
) -> String {
    let b64 = base64_encode(png);
    let mut out = String::with_capacity(b64.len() + 512);
    let filler = " ".repeat(inner_w);
    for _ in 0..img_rows {
        let _ = writeln!(
            out,
            "  {}│{}{bg_code}{filler}{}{}│{}",
            color.dim(),
            color.reset(),
            color.reset(),
            color.dim(),
            color.reset(),
        );
    }
    // Save cursor right below the frame rows, jump into the top-left interior cell,
    // place the image, and restore cursor so borders stay aligned even if C=1 is ignored.
    let _ = write!(out, "\x1b7\x1b[{img_rows}A\x1b[4G");
    append_kitty_chunks(&mut out, &b64, inner_w, img_rows);
    out.push_str("\x1b8");
    out
}

fn append_kitty_chunks(out: &mut String, b64: &str, cols: usize, rows: usize) {
    let bytes = b64.as_bytes();
    let chunks: Vec<&str> = bytes
        .chunks(KITTY_CHUNK_LEN)
        .map(|c| std::str::from_utf8(c).expect("base64 is valid ASCII"))
        .collect();
    for (idx, chunk) in chunks.iter().enumerate() {
        let more = usize::from(idx + 1 < chunks.len());
        if idx == 0 {
            let _ = write!(
                out,
                "\x1b_Ga=T,f=100,t=d,i={KITTY_IMAGE_ID},c={cols},r={rows},C=1,q=2,m={more};{chunk}\x1b\\"
            );
        } else {
            let _ = write!(out, "\x1b_Gm={more};{chunk}\x1b\\");
        }
    }
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let mut i = 0;
    while i + 3 <= input.len() {
        let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8) | input[i + 2] as u32;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(TABLE[((n >> 6) & 63) as usize] as char);
        out.push(TABLE[(n & 63) as usize] as char);
        i += 3;
    }
    match input.len() - i {
        1 => {
            let n = (input[i] as u32) << 16;
            out.push(TABLE[((n >> 18) & 63) as usize] as char);
            out.push(TABLE[((n >> 12) & 63) as usize] as char);
            out.push('=');
            out.push('=');
        }
        2 => {
            let n = ((input[i] as u32) << 16) | ((input[i + 1] as u32) << 8);
            out.push(TABLE[((n >> 18) & 63) as usize] as char);
            out.push(TABLE[((n >> 12) & 63) as usize] as char);
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
            out.push('=');
        }
        _ => {}
    }
    out
}

fn build_braille_preview_body(
    pm: &Pixmap,
    inner_w: usize,
    color: ColorMode,
    bg: [u8; 3],
    bg_code: &str,
    effective_mult: f32,
) -> String {
    let mut out = String::with_capacity(inner_w * (pm.height() as usize / 4) * 8);
    // Keep threshold proportional to brightness so dimmed previews remain legible.
    let thresh = ((18.0 * effective_mult).round() as u32).max(3);
    for y in (0..pm.height()).step_by(4) {
        let _ = write!(out, "  {}│{}{bg_code}", color.dim(), color.reset());
        render_braille_row(&mut out, pm, y, color, bg, thresh);
        let _ = writeln!(out, "{}{}│{}", color.reset(), color.dim(), color.reset());
    }
    out
}

fn render_braille_row(
    out: &mut String,
    pm: &Pixmap,
    y0: u32,
    color: ColorMode,
    bg: [u8; 3],
    thresh: u32,
) {
    // Unicode Braille dot bits: left col (0x01, 0x02, 0x04, 0x40), right col (0x08, 0x10, 0x20, 0x80).
    const DOTS: [[u8; 4]; 2] = [[0x01, 0x02, 0x04, 0x40], [0x08, 0x10, 0x20, 0x80]];
    let (w, h) = (pm.width(), pm.height());
    let data = pm.data();
    let mut prev_fg: Option<[u8; 3]> = None;

    for x0 in (0..w).step_by(2) {
        let mut mask = 0u8;
        let mut sum = [0u32; 3];
        let mut count = 0u32;
        for (dx, col_bits) in DOTS.iter().enumerate() {
            let x = x0 + dx as u32;
            if x >= w {
                continue;
            }
            for (dy, &bit) in col_bits.iter().enumerate() {
                let y = y0 + dy as u32;
                if y >= h {
                    continue;
                }
                let i = ((y * w + x) * 4) as usize;
                let rgb = [data[i], data[i + 1], data[i + 2]];
                let delta =
                    rgb[0].abs_diff(bg[0]).max(rgb[1].abs_diff(bg[1])).max(rgb[2].abs_diff(bg[2]))
                        as u32;
                if delta > thresh {
                    mask |= bit;
                    sum[0] += rgb[0] as u32;
                    sum[1] += rgb[1] as u32;
                    sum[2] += rgb[2] as u32;
                    count += 1;
                }
            }
        }
        if mask == 0 {
            out.push(' ');
            continue;
        }
        if color != ColorMode::Plain {
            let fg = [(sum[0] / count) as u8, (sum[1] / count) as u8, (sum[2] / count) as u8];
            if prev_fg != Some(fg) {
                out.push_str(&color.fg(fg));
                prev_fg = Some(fg);
            }
        }
        out.push(char::from_u32(0x2800 + mask as u32).unwrap_or(' '));
    }
}

/// Render `clock::render_frame` at high resolution, crop tightly around the lit
/// clock glyphs/seconds/AM-PM label, and resample cleanly into `w × h`.
fn render_cropped_preview(
    when: &DateTime<Local>,
    style: &ClockStyle,
    w: u32,
    h: u32,
    effective_mult: f32,
    high_dpi: bool,
) -> Pixmap {
    let (hi_w, hi_h) = if high_dpi { (960u32, 480u32) } else { (320u32, 160u32) };
    let mut hi = Pixmap::new(hi_w, hi_h).expect("valid preview pixmap");
    clock::render_frame(&mut hi, *when, style, 1.0, None);
    let hi_data = hi.data();
    let bg = style.background;

    let thresh = ((14.0 * effective_mult).round() as u8).max(2);
    let (mut min_x, mut min_y, mut max_x, mut max_y) = (hi_w, hi_h, 0u32, 0u32);
    for y in 0..hi_h {
        let row_off = (y * hi_w * 4) as usize;
        for x in 0..hi_w {
            let i = row_off + (x * 4) as usize;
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
        let pad_x = (bw * 0.06).max(6.0) as u32;
        let pad_y = (bh * 0.14).max(6.0) as u32;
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
    let pad_out_x = if high_dpi { 16.0 } else { 4.0 };
    let pad_out_y = if high_dpi { 8.0 } else { 0.0 };
    let avail_w = (w as f32 - pad_out_x).max(1.0);
    let avail_h = (h as f32 - pad_out_y).max(1.0);
    let scale = (avail_w / crop_w).min(avail_h / crop_h);
    let draw_w = crop_w * scale;
    let draw_h = crop_h * scale;
    let off_x = (w as f32 - draw_w) / 2.0;
    let off_y = (h as f32 - draw_h) / 2.0;

    let mut out = Pixmap::new(w, h).expect("valid preview output pixmap");
    let out_data = out.data_mut();
    for y in 0..h {
        let fy = (y as f32 + 0.5 - off_y) / scale + cy0 as f32 - 0.5;
        for x in 0..w {
            let fx = (x as f32 + 0.5 - off_x) / scale + cx0 as f32 - 0.5;
            let o = ((y * w + x) * 4) as usize;
            if fx < cx0 as f32 - 0.5
                || fy < cy0 as f32 - 0.5
                || fx > cx1 as f32 - 0.5
                || fy > cy1 as f32 - 0.5
            {
                out_data[o..o + 4].copy_from_slice(&[bg[0], bg[1], bg[2], 255]);
                continue;
            }
            let px = sample_bilinear(hi_data, hi_w, hi_h, fx, fy);
            out_data[o..o + 4].copy_from_slice(&[px[0], px[1], px[2], 255]);
        }
    }
    out
}

fn sample_bilinear(data: &[u8], w: u32, h: u32, fx: f32, fy: f32) -> [u8; 3] {
    let x = fx.clamp(0.0, (w - 1) as f32);
    let y = fy.clamp(0.0, (h - 1) as f32);
    let x0 = x.floor() as u32;
    let y0 = y.floor() as u32;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let tx = x - x0 as f32;
    let ty = y - y0 as f32;

    let idx = |px: u32, py: u32| ((py * w + px) * 4) as usize;
    let (i00, i10, i01, i11) = (idx(x0, y0), idx(x1, y0), idx(x0, y1), idx(x1, y1));
    [0, 1, 2].map(|c| {
        let top = data[i00 + c] as f32 * (1.0 - tx) + data[i10 + c] as f32 * tx;
        let bot = data[i01 + c] as f32 * (1.0 - tx) + data[i11 + c] as f32 * tx;
        (top * (1.0 - ty) + bot * ty).round().clamp(0.0, 255.0) as u8
    })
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
    let face = state.face.as_str();
    let secs = if state.face == ClockFace::Flip
        && state.seconds == SecondsStyle::Flip
        && state.flip_seconds_inline
    {
        "flip (inline)"
    } else {
        state.seconds.as_str()
    };
    let night = match (state.night_dim, state.night_color) {
        (Some(v), Some(c)) => format!(
            "{:.0}% · {} ({})",
            v * 100.0,
            clock::format_color(c),
            clock::format_night_hours(state.night_hours)
        ),
        (Some(v), None) => {
            format!("{:.0}% ({})", v * 100.0, clock::format_night_hours(state.night_hours))
        }
        (None, Some(c)) => {
            format!("{} ({})", clock::format_color(c), clock::format_night_hours(state.night_hours))
        }
        (None, None) => "off".to_string(),
    };
    let date = if state.date { state.date_format.as_str() } else { "hidden" };
    let fmt = if state.twelve_hour { "12h" } else { "24h" };
    let theme_prefix = match state.theme {
        Some(t) => format!("[{}] ", t.as_str()),
        None => String::new(),
    };
    let mut extras = Vec::new();
    if state.face == ClockFace::SevenSeg {
        if state.glow {
            extras.push("glow");
        }
        if state.slant {
            extras.push("slant");
        }
    }
    if matches!(state.face, ClockFace::SevenSeg | ClockFace::Minimal) && state.pulse_colon {
        extras.push("pulse");
    }
    if state.ambient == AmbientMode::Stars {
        extras.push("stars");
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
            "Look       {theme_prefix}{face} · {} on {} · {fmt} · seconds: {secs}",
            clock::format_color(state.color),
            clock::format_hex(state.background),
        ),
        format!("Dimming    {:.0}% brightness · night: {night}", state.brightness * 100.0),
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
        SystemdStatus::Unavailable => println!("  Service: systemctl not available (skipped)"),
        SystemdStatus::Skipped => println!("  Service: skipped"),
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
        assert_eq!(active_steps(&s).first(), Some(&Step::Theme));
        assert!(!active_steps(&s).contains(&Step::NightHours));
        s.night_dim = Some(0.35);
        assert!(active_steps(&s).contains(&Step::NightHours));
        s.night_dim = None;
        s.night_color = Some([0xff, 0x3b, 0x30]);
        assert!(active_steps(&s).contains(&Step::NightHours));
    }

    #[test]
    fn wizard_state_round_trips_through_toml() {
        let state = WizardState {
            timeout: 600,
            theme: Some(Theme::Airport),
            face: ClockFace::Flip,
            color: [0x7d, 0xd3, 0xfc],
            background: [0x06, 0x0a, 0x14],
            brightness: 0.8,
            night_dim: Some(0.35),
            night_color: Some([0xff, 0x3b, 0x30]),
            night_hours: NightHours { start_min: 21 * 60, end_min: 6 * 60 },
            ambient: AmbientMode::Stars,
            seconds: SecondsStyle::Flip,
            flip_seconds_inline: true,
            twelve_hour: true,
            date: true,
            date_format: "%a · %-d %b".to_string(),
            battery: true,
            drift: false,
            drift_amount: 0.045,
            scale: 1.2,
            glow: false,
            slant: false,
            pulse_colon: true,
            fade: true,
            inhibit_media: false,
            inhibit_audio: true,
        };
        let parsed = config::parse(&state.to_config().to_toml()).unwrap();
        assert_eq!(WizardState::from_config(&parsed), state);
    }

    #[test]
    fn rgb_to_ansi256_maps_black_white_and_amber() {
        assert_eq!(rgb_to_ansi256([0, 0, 0]), 16);
        assert_eq!(rgb_to_ansi256([255, 255, 255]), 231);
        assert_eq!(rgb_to_ansi256([0xff, 0xb0, 0x00]), 214);
    }

    #[test]
    fn base64_matches_rfc4648_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foob"), "Zm9vYg==");
        assert_eq!(base64_encode(b"fooba"), "Zm9vYmE=");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn kitty_chunks_split_payload_at_4096_bytes() {
        let mut out = String::new();
        let payload = "A".repeat(4096 + 12);
        append_kitty_chunks(&mut out, &payload, 64, 9);
        assert!(out.starts_with("\x1b_Ga=T,f=100,t=d,i=1,c=64,r=9,C=1,q=2,m=1;"));
        assert!(out.contains("\x1b\\\x1b_Gm=0;AAAAAAAAAAAA\x1b\\"));
    }

    #[test]
    fn braille_preview_renders_high_res_cells() {
        let state = WizardState::from_config(&Config::default());
        let when = sample_datetime(SAMPLE_HOUR, SAMPLE_MIN, SAMPLE_SEC_EVEN);
        let style = state.to_style("en");
        let pm = render_cropped_preview(&when, &style, 112, 32, 1.0, false);

        let mut plain = String::new();
        render_braille_row(&mut plain, &pm, 12, ColorMode::Plain, state.background, 18);
        assert_eq!(plain.chars().count(), 56);
        assert!(plain.chars().any(|c| ('\u{2801}'..='\u{28ff}').contains(&c)));

        let mut ansi = String::new();
        render_braille_row(&mut ansi, &pm, 12, ColorMode::TrueColor, state.background, 18);
        assert!(ansi.contains("\x1b[38;2;"));
    }

    #[test]
    fn preview_cache_reuses_identical_visual_key() {
        let state = WizardState::from_config(&Config::default());
        let meta = ScreenMeta::new(1, 1, "t", "s", "p");
        let mut cache = PreviewCache::new();
        let mut calls = 0;
        let k1 = PreviewCacheKey::from_state(&state, &meta, 64, 9, PreviewMode::Braille);
        let k2 = PreviewCacheKey::from_state(
            &WizardState { timeout: 999, drift: false, fade: false, ..state.clone() },
            &meta,
            64,
            9,
            PreviewMode::Braille,
        );
        let _ = cache.get_or_render(k1, || {
            calls += 1;
            "cached".to_string()
        });
        let got = cache.get_or_render(k2, || {
            calls += 1;
            "rebuilt".to_string()
        });
        assert_eq!(got, "cached");
        assert_eq!(calls, 1);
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
}
