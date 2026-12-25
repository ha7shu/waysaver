//! Clock rendering.
//!
//! Everything here is pure drawing into a [`tiny_skia::Pixmap`]: it knows nothing
//! about Wayland, which keeps it easy to test (see the `preview` subcommand).
//!
//! Supports four faces:
//!   * `seven-seg` – vector seven-segment digits with glow, slant, and pulsing colon
//!   * `minimal`   – large clean typography using the embedded font
//!   * `analog`    – minimal vector watch dial with cardinal ticks and smooth hands
//!   * `flip`      – mid-century split-flap cards with subtle hinge shading

use std::f32::consts::{FRAC_PI_2, TAU};

use chrono::{
    DateTime, Local, NaiveDateTime, Timelike,
    format::{Item, StrftimeItems},
};
use tiny_skia::{Color, FillRule, LineCap, Paint, PathBuilder, Pixmap, Stroke, Transform};
use ttf_parser::Face;

use crate::{
    locale,
    text::{self, Anchor, TextStyle},
};

/// Default `strftime` pattern for the date line (rendered in upper case).
pub const DEFAULT_DATE_FORMAT: &str = "%A · %-d %B %Y";

/// Clock face style.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum ClockFace {
    /// Vector seven-segment display.
    #[default]
    SevenSeg,
    /// Large clean text clock in the embedded font.
    Minimal,
    /// Minimal vector analog watch dial.
    Analog,
    /// Split-flap card clock.
    Flip,
}

impl ClockFace {
    /// Canonical kebab-case name used in CLI, config files, and UI labels.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SevenSeg => "seven-seg",
            Self::Minimal => "minimal",
            Self::Analog => "analog",
            Self::Flip => "flip",
        }
    }
}

/// How to show seconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum SecondsStyle {
    /// A thin progress bar under the clock.
    Bar,
    /// Small digits under the clock.
    Digits,
    /// A miniature animated split-flap seconds card.
    Flip,
    /// Don't show seconds.
    Off,
}

impl SecondsStyle {
    /// Canonical lowercase name used in CLI, config files, and UI labels.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Bar => "bar",
            Self::Digits => "digits",
            Self::Flip => "flip",
            Self::Off => "off",
        }
    }
}

/// Built-in theme presets (overridden by any explicit config key or CLI flag).
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Theme {
    /// Classic glowing amber seven-segment clock on pure black.
    RetroAmber,
    /// Clean white analog dial inspired by Braun instruments.
    Braun,
    /// Split-flap amber cards with inline seconds beside minutes.
    Airport,
    /// Crisp ice-blue minimal typography on pure black.
    MinimalIce,
    /// Terminal phosphor green seven-segment digits with seconds readout.
    Phosphor,
    /// Ultra-dim red nightstand analog dial.
    Nightstand,
}

impl Theme {
    /// Canonical kebab-case name used in CLI, config files, and UI labels.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RetroAmber => "retro-amber",
            Self::Braun => "braun",
            Self::Airport => "airport",
            Self::MinimalIce => "minimal-ice",
            Self::Phosphor => "phosphor",
            Self::Nightstand => "nightstand",
        }
    }

    /// Apply this preset's visual defaults onto `style`.
    pub fn apply(self, style: &mut ClockStyle) {
        match self {
            Self::RetroAmber => {
                style.face = ClockFace::SevenSeg;
                style.color = [0xff, 0xb0, 0x00];
                style.background = [0, 0, 0];
                style.seconds = SecondsStyle::Bar;
                style.glow = true;
                style.slant = true;
                style.pulse_colon = true;
            }
            Self::Braun => {
                style.face = ClockFace::Analog;
                style.color = [0xf2, 0xf2, 0xf2];
                style.background = [0x05, 0x05, 0x05];
                style.seconds = SecondsStyle::Bar;
                style.drift = true;
            }
            Self::Airport => {
                style.face = ClockFace::Flip;
                style.color = [0xff, 0xb0, 0x00];
                style.background = [0, 0, 0];
                style.seconds = SecondsStyle::Flip;
                style.flip_seconds_inline = true;
            }
            Self::MinimalIce => {
                style.face = ClockFace::Minimal;
                style.color = [0x7d, 0xd3, 0xfc];
                style.background = [0, 0, 0];
                style.seconds = SecondsStyle::Bar;
                style.pulse_colon = true;
            }
            Self::Phosphor => {
                style.face = ClockFace::SevenSeg;
                style.color = [0x39, 0xff, 0x88];
                style.background = [0, 0, 0];
                style.seconds = SecondsStyle::Digits;
                style.glow = true;
                style.slant = true;
            }
            Self::Nightstand => {
                style.face = ClockFace::Analog;
                style.color = [0xff, 0x45, 0x3a];
                style.background = [0, 0, 0];
                style.brightness = 0.45;
                style.night_dim = Some(0.25);
                style.night_color = Some([0xff, 0x3b, 0x30]);
                style.seconds = SecondsStyle::Off;
            }
        }
    }
}

/// Subtle OLED-safe background ambient effect.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, clap::ValueEnum)]
pub enum AmbientMode {
    /// Pure background only.
    #[default]
    None,
    /// Faint twinkling starfield (nearly all pixels remain black).
    Stars,
}

impl AmbientMode {
    /// Canonical lowercase name used in CLI, config files, and UI labels.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Stars => "stars",
        }
    }
}

/// Active split-flap transition for a single card.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlipTransition {
    /// Previous numeric value shown before the flip completes.
    pub from: u32,
    /// Normalized animation progress in `0.0..=1.0`.
    pub progress: f32,
}

/// Per-frame animation state passed to [`render_frame_animated`].
#[derive(Clone, Copy, Debug)]
pub struct RenderState {
    /// Fade-in factor in `0.0..=1.0`.
    pub fade: f32,
    /// Normalized OLED drift offset in `[-1.0, 1.0]` per axis.
    /// `(0.0, 0.0)` keeps the clock strictly centered.
    pub drift: (f32, f32),
    /// Seconds within the current minute including fractional part (`0.0..60.0`).
    pub sec_frac: f32,
    /// Monotonic animation time in seconds (drives ambient stars and timer pulse).
    pub anim_secs: f32,
    /// Optional active flip transition for the hour card.
    pub hour_flip: Option<FlipTransition>,
    /// Optional active flip transition for the minute card.
    pub minute_flip: Option<FlipTransition>,
    /// Optional active flip transition for the seconds flip card.
    pub second_flip: Option<FlipTransition>,
    /// Optional countdown remaining seconds when `--timer` is active.
    pub timer_remaining: Option<u64>,
}

impl RenderState {
    /// Centered, non-animating snapshot anchored at `now`.
    pub fn steady(now: DateTime<Local>, fade: f32) -> Self {
        let sec_frac = now.second() as f32 + now.nanosecond() as f32 / 1_000_000_000.0;
        Self {
            fade,
            drift: (0.0, 0.0),
            sec_frac,
            anim_secs: sec_frac,
            hour_flip: None,
            minute_flip: None,
            second_flip: None,
            timer_remaining: None,
        }
    }
}

/// Local time window `[start, end)` during which `night_dim` applies.
/// Supports wrapping past midnight (e.g. `22:00-07:00`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NightHours {
    pub start_min: u16,
    pub end_min: u16,
}

impl Default for NightHours {
    fn default() -> Self {
        Self { start_min: 22 * 60, end_min: 7 * 60 }
    }
}

impl NightHours {
    /// Returns whether `now`'s local clock time falls inside `[start, end)`.
    pub fn contains(self, now: &DateTime<Local>) -> bool {
        let mins = (now.hour() * 60 + now.minute()) as u16;
        if self.start_min == self.end_min {
            false
        } else if self.start_min < self.end_min {
            mins >= self.start_min && mins < self.end_min
        } else {
            mins >= self.start_min || mins < self.end_min
        }
    }
}

/// User-facing look & feel options.
#[derive(Clone, Debug)]
pub struct ClockStyle {
    /// Clock face (`seven-seg`, `minimal`, `analog`, or `flip`).
    pub face: ClockFace,
    /// Colour of lit segments and text, as RGB.
    pub color: [u8; 3],
    /// Background colour (pure black is best for OLED panels).
    pub background: [u8; 3],
    /// Overall brightness multiplier in `0.05..=1.0`.
    pub brightness: f32,
    /// Extra brightness multiplier applied during `night_hours`.
    pub night_dim: Option<f32>,
    /// Optional accent colour override applied during `night_hours`.
    pub night_color: Option<[u8; 3]>,
    /// Local time window for `night_dim` and `night_color`.
    pub night_hours: NightHours,
    /// Subtle OLED-safe background ambient effect.
    pub ambient: AmbientMode,
    pub seconds: SecondsStyle,
    /// In `flip` mode with `seconds = flip`, show the seconds card beside minutes.
    pub flip_seconds_inline: bool,
    /// 12-hour clock (with an AM/PM label) instead of 24-hour.
    pub twelve_hour: bool,
    /// Slowly move the clock around to reduce burn-in on OLED panels.
    pub drift: bool,
    /// Maximum drift amplitude per axis as a fraction of screen dimensions (`0.0..=0.10`).
    pub drift_amount: f32,
    /// Text scale multiplier for date, battery, and AM/PM labels (`0.6..=1.6`).
    pub scale: f32,
    /// Soft glow around lit segments (`seven-seg` face).
    pub glow: bool,
    /// Italic-style slant on the digits (`seven-seg` face).
    pub slant: bool,
    /// Dim the colon on odd seconds.
    pub pulse_colon: bool,
    /// Smoothly fade in when `waysaver show` starts.
    pub fade: bool,
    /// Show an optional laptop battery line below the date.
    pub show_battery: bool,
    /// `strftime` pattern for the date line; `None` hides it.
    pub date_format: Option<String>,
    /// Two-letter ISO language code for weekday/month names.
    pub lang: String,
    /// Optional session countdown duration in seconds (CLI-only).
    pub timer_secs: Option<u64>,
}

impl Default for ClockStyle {
    fn default() -> Self {
        Self {
            face: ClockFace::SevenSeg,
            color: [0xff, 0xb0, 0x00], // amber
            background: [0, 0, 0],
            brightness: 1.0,
            night_dim: None,
            night_color: None,
            night_hours: NightHours::default(),
            ambient: AmbientMode::None,
            seconds: SecondsStyle::Bar,
            flip_seconds_inline: false,
            twelve_hour: false,
            drift: true,
            drift_amount: DRIFT_FRACTION,
            scale: 1.0,
            glow: true,
            slant: true,
            pulse_colon: true,
            fade: true,
            show_battery: false,
            date_format: Some(DEFAULT_DATE_FORMAT.to_string()),
            lang: locale::system_lang(),
            timer_secs: None,
        }
    }
}

/// Return the built-in colour name for `rgb`, if it matches one.
pub fn color_name(rgb: [u8; 3]) -> Option<&'static str> {
    match rgb {
        [0xff, 0xb0, 0x00] => Some("amber"),
        [0x39, 0xff, 0x88] => Some("green"),
        [0x7d, 0xd3, 0xfc] => Some("ice"),
        [0xff, 0x6b, 0x8b] => Some("rose"),
        [0xb7, 0x94, 0xf6] => Some("violet"),
        [0xf2, 0xf2, 0xf2] => Some("white"),
        _ => None,
    }
}

/// Format an RGB colour as lowercase `#rrggbb`.
pub fn format_hex(rgb: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2])
}

/// Format a colour as a built-in name if known, otherwise `#rrggbb`.
pub fn format_color(rgb: [u8; 3]) -> String {
    color_name(rgb).map(str::to_string).unwrap_or_else(|| format_hex(rgb))
}

/// Format a [`NightHours`] window as `HH:MM-HH:MM`.
pub fn format_night_hours(nh: NightHours) -> String {
    format!(
        "{:02}:{:02}-{:02}:{:02}",
        nh.start_min / 60,
        nh.start_min % 60,
        nh.end_min / 60,
        nh.end_min % 60
    )
}

/// Parse a colour name (`amber`, `green`, `ice`, `rose`, `violet`, `white`) or `#rrggbb`.
pub fn parse_color(s: &str) -> Result<[u8; 3], String> {
    let named = match s.trim().to_ascii_lowercase().as_str() {
        "amber" => Some([0xff, 0xb0, 0x00]),
        "green" => Some([0x39, 0xff, 0x88]),
        "ice" => Some([0x7d, 0xd3, 0xfc]),
        "rose" => Some([0xff, 0x6b, 0x8b]),
        "violet" => Some([0xb7, 0x94, 0xf6]),
        "white" => Some([0xf2, 0xf2, 0xf2]),
        _ => None,
    };
    if let Some(c) = named {
        return Ok(c);
    }
    let trimmed = s.trim();
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!(
            "expected a colour name (amber, green, ice, rose, violet, white) or #rrggbb, got '{s}'"
        ));
    }
    let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).map_err(|e| e.to_string());
    Ok([byte(0)?, byte(2)?, byte(4)?])
}

/// Reject `strftime` patterns chrono can't format (formatting them would panic).
pub fn validate_date_format(s: &str) -> Result<String, String> {
    if StrftimeItems::new(s).any(|item| matches!(item, Item::Error)) {
        Err(format!("invalid date format '{s}' (see `man strftime`)"))
    } else {
        Ok(s.to_string())
    }
}

/// Parse a flip-animation progress override in `0.0..=1.0` (used by `preview`).
pub fn parse_unit_float(s: &str) -> Result<f32, String> {
    let v: f32 =
        s.trim().parse().map_err(|_| format!("expected a number in 0.0..=1.0, got '{s}'"))?;
    if !v.is_finite() || !(0.0..=1.0).contains(&v) {
        return Err(format!("value must be between 0.0 and 1.0, got '{s}'"));
    }
    Ok(v)
}

/// Parse a brightness multiplier in `0.05..=1.0`.
pub fn parse_brightness(s: &str) -> Result<f32, String> {
    let v: f32 =
        s.trim().parse().map_err(|_| format!("expected a number in 0.05..=1.0, got '{s}'"))?;
    if !v.is_finite() || !(0.05..=1.0).contains(&v) {
        return Err(format!("brightness must be between 0.05 and 1.0, got '{s}'"));
    }
    Ok(v)
}

/// Parse an OLED drift amplitude fraction in `0.0..=0.10`.
pub fn parse_drift_amount(s: &str) -> Result<f32, String> {
    let v: f32 =
        s.trim().parse().map_err(|_| format!("expected a number in 0.0..=0.10, got '{s}'"))?;
    if !v.is_finite() || !(0.0..=0.10).contains(&v) {
        return Err(format!("drift_amount must be between 0.0 and 0.10, got '{s}'"));
    }
    Ok(v)
}

/// Parse a date/battery/label scale multiplier in `0.6..=1.6`.
pub fn parse_scale(s: &str) -> Result<f32, String> {
    let v: f32 =
        s.trim().parse().map_err(|_| format!("expected a number in 0.6..=1.6, got '{s}'"))?;
    if !v.is_finite() || !(0.6..=1.6).contains(&v) {
        return Err(format!("scale must be between 0.6 and 1.6, got '{s}'"));
    }
    Ok(v)
}

/// Parse a countdown duration like `90`, `90s`, `25m`, `1h30m`, `05:30`, or `01:02:03`.
pub fn parse_duration(s: &str) -> Result<u64, String> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Err("duration cannot be empty".to_string());
    }
    let total = if trimmed.contains(':') {
        let parts: Vec<&str> = trimmed.split(':').collect();
        if !(2..=3).contains(&parts.len()) {
            return Err(format!("invalid duration '{s}' (use MM:SS or HH:MM:SS)"));
        }
        let mut secs = 0u64;
        for part in parts {
            let n: u64 = part.parse().map_err(|_| format!("invalid duration '{s}'"))?;
            secs =
                secs.checked_mul(60).and_then(|v| v.checked_add(n)).ok_or("duration overflow")?;
        }
        secs
    } else if trimmed.bytes().all(|b| b.is_ascii_digit()) {
        trimmed.parse::<u64>().map_err(|_| format!("invalid duration '{s}'"))?
    } else {
        let mut num = 0u64;
        let mut has_digit = false;
        let mut sum = 0u64;
        for ch in trimmed.chars() {
            if let Some(d) = ch.to_digit(10) {
                num = num
                    .checked_mul(10)
                    .and_then(|v| v.checked_add(u64::from(d)))
                    .ok_or("duration overflow")?;
                has_digit = true;
            } else {
                if !has_digit {
                    return Err(format!("invalid duration '{s}' (e.g. 25m, 1h30m, 90s)"));
                }
                let mult = match ch.to_ascii_lowercase() {
                    's' => 1,
                    'm' => 60,
                    'h' => 3600,
                    _ => return Err(format!("unknown unit '{ch}' in duration '{s}'")),
                };
                let add = num.checked_mul(mult).ok_or("duration overflow")?;
                sum = sum.checked_add(add).ok_or("duration overflow")?;
                num = 0;
                has_digit = false;
            }
        }
        if has_digit {
            sum = sum.checked_add(num).ok_or("duration overflow")?;
        }
        sum
    };
    if total == 0 {
        return Err("duration must be at least 1 second".to_string());
    }
    Ok(total)
}

/// Parse a `HH:MM-HH:MM` night window (24-hour local time).
pub fn parse_night_hours(s: &str) -> Result<NightHours, String> {
    let Some((start, end)) = s.trim().split_once('-') else {
        return Err(format!("expected 'HH:MM-HH:MM', got '{s}'"));
    };
    let parse_hhmm = |part: &str| -> Result<u16, String> {
        let Some((hh, mm)) = part.trim().split_once(':') else {
            return Err(format!("expected 'HH:MM', got '{part}'"));
        };
        if hh.len() != 2 || mm.len() != 2 {
            return Err(format!("expected two-digit 'HH:MM', got '{part}'"));
        }
        let h: u16 = hh.parse().map_err(|_| format!("invalid hour in '{part}'"))?;
        let m: u16 = mm.parse().map_err(|_| format!("invalid minute in '{part}'"))?;
        if h >= 24 || m >= 60 {
            return Err(format!("time out of range in '{part}'"));
        }
        Ok(h * 60 + m)
    };
    Ok(NightHours { start_min: parse_hhmm(start)?, end_min: parse_hhmm(end)? })
}

/// Blend `color` toward `bg` by `factor` in `0.0..=1.0` so dimming works cleanly
/// on both pure-black and tinted backgrounds.
fn effective_color(color: [u8; 3], bg: [u8; 3], factor: f32) -> [u8; 3] {
    let f = factor.clamp(0.0, 1.0);
    [0, 1, 2].map(|i| {
        let c = bg[i] as f32 + (color[i] as f32 - bg[i] as f32) * f;
        c.round().clamp(0.0, 255.0) as u8
    })
}

/// Parse `YYYY-MM-DD HH:MM:SS` in local time (used by `preview --at`).
pub fn parse_local_datetime(s: &str) -> Result<DateTime<Local>, String> {
    NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S")
        .map_err(|e| format!("expected 'YYYY-MM-DD HH:MM:SS': {e}"))?
        .and_local_timezone(Local)
        .earliest()
        .ok_or_else(|| "that local time does not exist".to_string())
}

// Segment bit layout:   aaa
//                      f   b
//                       ggg
//                      e   c
//                       ddd
const SEGMENTS: [u8; 10] = [
    0x3F, // 0
    0x06, // 1
    0x5B, // 2
    0x4F, // 3
    0x66, // 4
    0x6D, // 5
    0x7D, // 6
    0x07, // 7
    0x7F, // 8
    0x6F, // 9
];

// Layout constants, all expressed as fractions of the digit height `h`.
const DIGIT_W: f32 = 0.55;
const THICKNESS: f32 = 0.13;
const GAP: f32 = 0.30;
const COLON_W: f32 = 0.25;
/// Horizontal run of segment centre-lines in "HH:MM", in units of `h`.
const GRID_UNITS: f32 = 4.0 * DIGIT_W + COLON_W + 4.0 * GAP;
/// Glow is a stack of faint, progressively wider strokes (as multiples of the
/// segment thickness). Many thin steps avoid visible banding.
const GLOW_STEPS: [f32; 6] = [1.25, 1.45, 1.65, 1.85, 2.05, 2.25];
const GLOW_ALPHA: u8 = 9;
/// Maximum horizontal/vertical drift as a fraction of the screen dimension.
const DRIFT_FRACTION: f32 = 0.028;
/// Faint alpha for unlit ("ghost") segments and track lines so they stay subtle on dark displays.
const GHOST_ALPHA: u8 = 5;
const BAR_TRACK_ALPHA: u8 = 18;
const COLON_DIM_ALPHA: u8 = 45;
/// Horizontal shear of the slanted digits (tan of the angle).
const SLANT: f32 = 0.10;

/// Draw one frame of the clock onto `pm` with full brightness (no fade, no battery).
#[cfg(test)]
pub fn render(pm: &mut Pixmap, now: DateTime<Local>, style: &ClockStyle) {
    render_frame(pm, now, style, 1.0, None);
}

/// Draw one frame of the clock onto `pm`, cleared to the background first.
///
/// Uses a centered, steady [`RenderState`] (no drift offset or mid-flip frame).
pub fn render_frame(
    pm: &mut Pixmap,
    now: DateTime<Local>,
    style: &ClockStyle,
    fade: f32,
    battery: Option<&str>,
) {
    render_frame_animated(pm, now, style, &RenderState::steady(now, fade), battery);
}

/// Reusable cache of split-flap card faces, scratch half-buffers, and seven-segment
/// glyph paths so 60 fps animations stay nearly allocation-free.
#[derive(Default)]
pub struct RenderCache {
    flip_cards: Vec<(CardCacheKey, Pixmap)>,
    flip_scratch: Option<Pixmap>,
    /// Two slots prevent thrashing between main digits (`dh`) and seconds digits (`sec_h`).
    seg_paths: [Option<(u32, [Option<tiny_skia::Path>; 7])>; 2],
    seg_next_evict: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CardCacheKey {
    w: u32,
    h: u32,
    label: String,
    fg: [u8; 3],
    bg: [u8; 3],
    corner_badge: Option<&'static str>,
}

impl RenderCache {
    /// Holds `HH`, `MM`, `SS` (`to` + `from`) across two monitors with different sizes.
    const MAX_CARDS: usize = 12;

    fn ensure_card(&mut self, key: CardCacheKey, spec: &CardSpec<'_>) -> Option<usize> {
        if let Some(pos) = self.flip_cards.iter().position(|(k, _)| k == &key) {
            return Some(pos);
        }
        let pm = render_card_pixmap(&key, spec)?;
        if self.flip_cards.len() >= Self::MAX_CARDS {
            self.flip_cards.remove(0);
        }
        self.flip_cards.push((key, pm));
        Some(self.flip_cards.len() - 1)
    }

    fn seg_paths(&mut self, h: f32) -> &[Option<tiny_skia::Path>; 7] {
        let bits = h.to_bits();
        if let Some(idx) =
            self.seg_paths.iter().position(|slot| matches!(slot, Some((b, _)) if *b == bits))
        {
            return &self.seg_paths[idx].as_ref().expect("matched Some").1;
        }
        let slot = self.seg_paths.iter().position(Option::is_none).unwrap_or_else(|| {
            let idx = self.seg_next_evict;
            self.seg_next_evict = 1 - self.seg_next_evict;
            idx
        });
        self.seg_paths[slot] = Some((bits, build_digit_paths(h)));
        &self.seg_paths[slot].as_ref().expect("just populated").1
    }
}

/// Draw one frame of the clock onto `pm` with live animation state.
pub fn render_frame_animated(
    pm: &mut Pixmap,
    now: DateTime<Local>,
    style: &ClockStyle,
    state: &RenderState,
    battery: Option<&str>,
) {
    render_frame_inner(pm, now, style, state, battery, None);
}

/// Draw one frame of the clock onto `pm`, reusing `cache` for cards, scratch buffers, and paths.
pub fn render_frame_with_cache(
    pm: &mut Pixmap,
    now: DateTime<Local>,
    style: &ClockStyle,
    state: &RenderState,
    battery: Option<&str>,
    cache: &mut RenderCache,
) {
    render_frame_inner(pm, now, style, state, battery, Some(cache));
}

fn render_frame_inner(
    pm: &mut Pixmap,
    now: DateTime<Local>,
    style: &ClockStyle,
    state: &RenderState,
    battery: Option<&str>,
    card_cache: Option<&mut RenderCache>,
) {
    let bg = style.background;
    pm.fill(Color::from_rgba8(bg[0], bg[1], bg[2], 255));

    let (w, h) = (pm.width() as f32, pm.height() as f32);
    if w < 8.0 || h < 8.0 {
        return;
    }

    let is_night = style.night_hours.contains(&now);
    let night_mult = style.night_dim.filter(|_| is_night).unwrap_or(1.0);
    let base_color = if is_night { style.night_color.unwrap_or(style.color) } else { style.color };
    let timer_rem = state.timer_remaining.or(style.timer_secs);
    let done_pulse = if timer_rem == Some(0) {
        0.42 + 0.58 * (0.5 + 0.5 * (state.anim_secs * std::f32::consts::PI).cos())
    } else {
        1.0
    };
    let fg =
        effective_color(base_color, bg, style.brightness * night_mult * state.fade * done_pulse);

    if style.ambient == AmbientMode::Stars {
        draw_ambient_stars(pm, w, h, fg, state.anim_secs);
    }

    let face = text::font();
    let (hour, minute, second, sec_frac, is_timer, ampm_enabled) = match timer_rem {
        Some(rem) if rem >= 3600 => {
            let s = (rem % 60) as u32;
            ((rem / 3600).min(99) as u32, ((rem % 3600) / 60) as u32, s, s as f32, true, false)
        }
        Some(rem) => {
            let m = (rem / 60) as u32;
            let s = (rem % 60) as u32;
            (m, s, s, s as f32, true, false)
        }
        None => {
            let hr = if style.twelve_hour {
                match now.hour() % 12 {
                    0 => 12,
                    x => x,
                }
            } else {
                now.hour()
            };
            (
                hr,
                now.minute(),
                now.second(),
                state.sec_frac.clamp(0.0, 59.999),
                false,
                style.twelve_hour,
            )
        }
    };

    let date = if is_timer {
        let total = style.timer_secs.unwrap_or(0);
        let label = if timer_rem == Some(0) {
            "TIMER DONE".to_string()
        } else {
            format!("TIMER · {}", format_timer_label(total))
        };
        Some(label)
    } else {
        style
            .date_format
            .as_deref()
            .map(|fmt| locale::format_date(&now, fmt, &style.lang))
            .filter(|s| !s.trim().is_empty())
    };
    let battery = if style.show_battery { battery.filter(|s| !s.trim().is_empty()) } else { None };

    let mut frame = FrameData {
        w,
        h,
        now,
        hour,
        minute,
        second,
        sec_frac,
        fg,
        date,
        battery,
        face: &face,
        style,
        state,
        ampm_enabled,
        is_timer,
        card_cache,
    };
    match style.face {
        ClockFace::SevenSeg => render_seven_seg(pm, &mut frame),
        ClockFace::Minimal => render_minimal(pm, &mut frame),
        ClockFace::Analog => render_analog(pm, &mut frame),
        ClockFace::Flip => render_flip(pm, &mut frame),
    }
}

fn format_timer_label(secs: u64) -> String {
    if secs >= 3600 {
        format!("{}:{:02}:{:02}", secs / 3600, (secs % 3600) / 60, secs % 60)
    } else {
        format!("{:02}:{:02}", secs / 60, secs % 60)
    }
}

/// Deterministic OLED-safe twinkling starfield using pure integer hashing.
fn draw_ambient_stars(pm: &mut Pixmap, w: f32, h: f32, fg: [u8; 3], anim_secs: f32) {
    const STAR_COUNT: u32 = 56;
    let hash = |mut x: u32| -> u32 {
        x = x.wrapping_mul(0x7feb_352d);
        x ^= x >> 15;
        x = x.wrapping_mul(0x846c_a68b);
        x ^ (x >> 16)
    };
    for i in 0..STAR_COUNT {
        let hx = hash(i.wrapping_mul(3) + 1);
        let hy = hash(i.wrapping_mul(3) + 2);
        let hp = hash(i.wrapping_mul(3) + 3);
        let sx = (hx as f32 / u32::MAX as f32) * w;
        let sy = (hy as f32 / u32::MAX as f32) * h;
        let phase = (hp & 0xffff) as f32 / 65535.0 * TAU;
        let speed = 0.25 + ((hp >> 16) & 0xff) as f32 / 255.0 * 0.65;
        let twinkle = 0.5 + 0.5 * (anim_secs * speed + phase).sin();
        let alpha = (6.0 + 30.0 * twinkle).round() as u8;
        let radius = 0.9 + ((hp >> 24) & 0x3) as f32 * 0.35;
        if let Some(circle) = PathBuilder::from_circle(sx, sy, radius) {
            pm.fill_path(
                &circle,
                &paint_rgba(fg, alpha),
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
    }
}

struct FrameData<'a> {
    w: f32,
    h: f32,
    now: DateTime<Local>,
    hour: u32,
    minute: u32,
    second: u32,
    sec_frac: f32,
    fg: [u8; 3],
    date: Option<String>,
    battery: Option<&'a str>,
    face: &'a Face<'static>,
    style: &'a ClockStyle,
    state: &'a RenderState,
    ampm_enabled: bool,
    is_timer: bool,
    card_cache: Option<&'a mut RenderCache>,
}

impl FrameData<'_> {
    fn anchor(&self, block_h: f32) -> (f32, f32) {
        let mut cx = self.w / 2.0;
        let mut top = (self.h - block_h) / 2.0;
        if self.style.drift {
            let amp = self.style.drift_amount.clamp(0.0, 0.10);
            cx += (self.state.drift.0.clamp(-1.0, 1.0) * self.w * amp).round();
            top += (self.state.drift.1.clamp(-1.0, 1.0) * self.h * amp).round();
        }
        (cx, top)
    }

    fn colon_alpha(&self) -> u8 {
        if !self.style.pulse_colon {
            return 255;
        }
        // Smooth raised-cosine pulse: full brightness on even seconds, dimmed on odd seconds.
        let wave = 0.5 + 0.5 * (self.sec_frac * std::f32::consts::PI).cos();
        (COLON_DIM_ALPHA as f32 + (255.0 - COLON_DIM_ALPHA as f32) * wave).round() as u8
    }

    fn footer_metrics(&self, dh: f32, outer_w: f32, cap: f32) -> FooterMetrics {
        let scale = self.style.scale.clamp(0.6, 1.6);
        let tracking = 0.30;
        let date_size = self.date.as_deref().map_or(0.0, |d| {
            let unit = text::measure(self.face, d, 1.0, tracking).max(0.001);
            (dh * 0.125 * scale).min(outer_w / unit)
        });
        let bat_tracking = 0.25;
        let bat_size = self.battery.map_or(0.0, |b| {
            let unit = text::measure(self.face, b, 1.0, bat_tracking).max(0.001);
            (dh * 0.095 * scale).min(outer_w / unit)
        });
        let gap_date = dh * 0.30;
        let gap_bat = if self.date.is_some() { dh * 0.18 } else { gap_date };
        let mut extra_h = 0.0;
        if self.date.is_some() {
            extra_h += gap_date + date_size * cap;
        }
        if self.battery.is_some() {
            extra_h += gap_bat + bat_size * cap;
        }
        FooterMetrics { tracking, date_size, bat_tracking, bat_size, gap_date, gap_bat, extra_h }
    }

    fn draw_labels(&self, pm: &mut Pixmap, cx: f32, mut y: f32, cap: f32, fm: &FooterMetrics) {
        if let Some(date) = self.date.as_deref() {
            let baseline = y + fm.gap_date + fm.date_size * cap;
            let paint = paint_rgba(self.fg, 165);
            text::draw(
                pm,
                self.face,
                date,
                (cx, baseline),
                &TextStyle {
                    size: fm.date_size,
                    tracking: fm.tracking,
                    anchor: Anchor::Center,
                    paint: &paint,
                },
            );
            y = baseline;
        }
        if let Some(bat) = self.battery {
            let baseline = y + fm.gap_bat + fm.bat_size * cap;
            let paint = paint_rgba(self.fg, 125);
            text::draw(
                pm,
                self.face,
                bat,
                (cx, baseline),
                &TextStyle {
                    size: fm.bat_size,
                    tracking: fm.bat_tracking,
                    anchor: Anchor::Center,
                    paint: &paint,
                },
            );
        }
    }
}

struct FooterMetrics {
    tracking: f32,
    date_size: f32,
    bat_tracking: f32,
    bat_size: f32,
    gap_date: f32,
    gap_bat: f32,
    extra_h: f32,
}

fn draw_seconds_bar(
    pm: &mut Pixmap,
    x0: f32,
    x1: f32,
    y: f32,
    bar_h: f32,
    fg: [u8; 3],
    sec_frac: f32,
) {
    let r = bar_h / 2.0;
    let (a, b) = (x0 + r, x1 - r);
    let cy = y + r;
    let stroke = Stroke { width: bar_h, line_cap: LineCap::Round, ..Stroke::default() };
    stroke_line(pm, (a, cy), (b, cy), &paint_rgba(fg, BAR_TRACK_ALPHA), &stroke);
    if sec_frac > 0.01 {
        let fill_to = a + (b - a) * (sec_frac / 60.0).clamp(0.0, 1.0);
        stroke_line(pm, (a, cy), (fill_to, cy), &paint_rgba(fg, 215), &stroke);
    }
}

fn render_seven_seg(pm: &mut Pixmap, f: &mut FrameData<'_>) {
    let style = f.style;
    let skew = if style.slant { SLANT } else { 0.0 };
    let cap = text::cap_ratio(f.face);

    let dh = (f.h * 0.34).min(f.w * 0.78 / (GRID_UNITS + THICKNESS + skew));
    let t = THICKNESS * dh;
    let grid_w = GRID_UNITS * dh;
    let outer_w = grid_w + t;

    let fm = f.footer_metrics(dh, outer_w, cap);
    let bar_h = (dh * 0.018).max(2.0);
    let sec_h = dh * 0.26;
    let sec_flip_h = dh * 0.36;
    let sec_flip_w = sec_flip_h * 1.18;
    let gap_clock = dh * 0.24;

    let mut block_h = dh + fm.extra_h;
    match style.seconds {
        SecondsStyle::Bar => block_h += gap_clock + bar_h,
        SecondsStyle::Digits => block_h += gap_clock + sec_h + t,
        SecondsStyle::Flip => block_h += gap_clock + sec_flip_h,
        SecondsStyle::Off => {}
    }

    let (cx, top) = f.anchor(block_h);
    let left = cx - grid_w / 2.0;

    let yc = top + dh / 2.0;
    let ts = skew_transform(skew, yc);
    let lead = if f.ampm_enabled && f.hour < 10 { None } else { Some((f.hour / 10) as u8) };
    let digits =
        [lead, Some((f.hour % 10) as u8), Some((f.minute / 10) as u8), Some((f.minute % 10) as u8)];

    let colon_alpha = f.colon_alpha();
    let mut x = left;
    for (i, d) in digits.iter().enumerate() {
        draw_digit(pm, (x, top), dh, *d, f.fg, ts, style.glow, &mut f.card_cache);
        x += (DIGIT_W + GAP) * dh;
        if i == 1 {
            draw_colon(pm, (x + COLON_W * dh / 2.0, top), dh, f.fg, ts, style.glow, colon_alpha);
            x += (COLON_W + GAP) * dh;
        }
    }

    if f.ampm_enabled {
        let label = if f.now.hour() < 12 { "AM" } else { "PM" };
        let paint = paint_rgba(f.fg, 150);
        text::draw(
            pm,
            f.face,
            label,
            (left + grid_w + t / 2.0, top - dh * 0.10),
            &TextStyle {
                size: dh * 0.11 * style.scale.clamp(0.6, 1.6),
                tracking: 0.2,
                anchor: Anchor::Right,
                paint: &paint,
            },
        );
    }

    let mut y = top + dh;
    match style.seconds {
        SecondsStyle::Bar => {
            y += gap_clock;
            draw_seconds_bar(
                pm,
                left - t / 2.0,
                left + grid_w + t / 2.0,
                y,
                bar_h,
                f.fg,
                f.sec_frac,
            );
            y += bar_h;
        }
        SecondsStyle::Digits => {
            y += gap_clock;
            let sw = (2.0 * DIGIT_W + GAP) * sec_h;
            let sx = cx - sw / 2.0;
            let ts = skew_transform(skew, y + sec_h / 2.0);
            draw_digit(
                pm,
                (sx, y),
                sec_h,
                Some((f.second / 10) as u8),
                f.fg,
                ts,
                false,
                &mut f.card_cache,
            );
            let nx = sx + (DIGIT_W + GAP) * sec_h;
            draw_digit(
                pm,
                (nx, y),
                sec_h,
                Some((f.second % 10) as u8),
                f.fg,
                ts,
                false,
                &mut f.card_cache,
            );
            y += sec_h + t;
        }
        SecondsStyle::Flip => {
            y += gap_clock;
            draw_flip_card(
                pm,
                f,
                &FlipCardSpec {
                    origin: (cx - sec_flip_w / 2.0, y),
                    size: (sec_flip_w, sec_flip_h),
                    value: f.second,
                    pad_zero: true,
                    flip: f.state.second_flip,
                    cap,
                    corner_badge: None,
                },
            );
            y += sec_flip_h;
        }
        SecondsStyle::Off => {}
    }

    f.draw_labels(pm, cx, y, cap, &fm);
}

fn render_minimal(pm: &mut Pixmap, f: &mut FrameData<'_>) {
    let style = f.style;
    let cap = text::cap_ratio(f.face);
    let tracking = 0.04;

    let h_str = if f.ampm_enabled { format!("{}", f.hour) } else { format!("{:02}", f.hour) };
    let m_str = format!("{:02}", f.minute);
    let full = format!("{h_str}:{m_str}");
    let unit_w = text::measure(f.face, &full, 1.0, tracking).max(0.001);

    // `main_size` is the font em size; `cap_h` is the visible digit height.
    let main_size = (f.h * 0.44).min(f.w * 0.80 / unit_w);
    let cap_h = main_size * cap;
    let outer_w = unit_w * main_size;

    let fm = f.footer_metrics(cap_h * 1.05, outer_w, cap);
    let bar_h = (cap_h * 0.018).max(2.0);
    let sec_size = main_size * 0.24;
    let sec_flip_h = cap_h * 0.38;
    let sec_flip_w = sec_flip_h * 1.18;
    let gap_clock = cap_h * 0.22;

    let mut block_h = cap_h + fm.extra_h;
    match style.seconds {
        SecondsStyle::Bar => block_h += gap_clock + bar_h,
        SecondsStyle::Digits => block_h += gap_clock + sec_size * cap,
        SecondsStyle::Flip => block_h += gap_clock + sec_flip_h,
        SecondsStyle::Off => {}
    }

    let (cx, top) = f.anchor(block_h);
    let left = cx - outer_w / 2.0;
    let baseline = top + cap_h;

    let hw = text::measure(f.face, &h_str, main_size, tracking);
    let cw = text::measure(f.face, ":", main_size, tracking);
    let gap = tracking * main_size;

    let solid = paint_rgba(f.fg, 245);
    let colon_paint = paint_rgba(f.fg, f.colon_alpha().min(245));

    text::draw(
        pm,
        f.face,
        &h_str,
        (left + hw / 2.0, baseline),
        &TextStyle { size: main_size, tracking, anchor: Anchor::Center, paint: &solid },
    );
    text::draw(
        pm,
        f.face,
        ":",
        (left + hw + gap + cw / 2.0, baseline),
        &TextStyle { size: main_size, tracking, anchor: Anchor::Center, paint: &colon_paint },
    );
    let right_x = left + outer_w;
    text::draw(
        pm,
        f.face,
        &m_str,
        (right_x, baseline),
        &TextStyle { size: main_size, tracking, anchor: Anchor::Right, paint: &solid },
    );

    if f.ampm_enabled {
        let label = if f.now.hour() < 12 { "AM" } else { "PM" };
        let paint = paint_rgba(f.fg, 150);
        text::draw(
            pm,
            f.face,
            label,
            (right_x, top - cap_h * 0.08),
            &TextStyle {
                size: cap_h * 0.12 * style.scale.clamp(0.6, 1.6),
                tracking: 0.2,
                anchor: Anchor::Right,
                paint: &paint,
            },
        );
    }

    let mut y = top + cap_h;
    match style.seconds {
        SecondsStyle::Bar => {
            y += gap_clock;
            draw_seconds_bar(pm, left, right_x, y, bar_h, f.fg, f.sec_frac);
            y += bar_h;
        }
        SecondsStyle::Digits => {
            y += gap_clock + sec_size * cap;
            let s_str = format!("{:02}", f.second);
            let paint = paint_rgba(f.fg, 200);
            text::draw(
                pm,
                f.face,
                &s_str,
                (cx, y),
                &TextStyle {
                    size: sec_size,
                    tracking: 0.22,
                    anchor: Anchor::Center,
                    paint: &paint,
                },
            );
        }
        SecondsStyle::Flip => {
            y += gap_clock;
            draw_flip_card(
                pm,
                f,
                &FlipCardSpec {
                    origin: (cx - sec_flip_w / 2.0, y),
                    size: (sec_flip_w, sec_flip_h),
                    value: f.second,
                    pad_zero: true,
                    flip: f.state.second_flip,
                    cap,
                    corner_badge: None,
                },
            );
            y += sec_flip_h;
        }
        SecondsStyle::Off => {}
    }

    f.draw_labels(pm, cx, y, cap, &fm);
}

fn render_analog(pm: &mut Pixmap, f: &mut FrameData<'_>) {
    let style = f.style;
    let cap = text::cap_ratio(f.face);
    let diameter = (f.h * 0.62).min(f.w * 0.64);
    let r = (diameter / 2.0).max(2.0);
    let outer_w = diameter;

    let fm = f.footer_metrics(r * 0.68, outer_w.max(r * 2.2), cap);
    let block_h = diameter + fm.extra_h;
    let (cx, top) = f.anchor(block_h);
    let cy = top + r;

    // Subtle outer hairline bezel.
    if let Some(ring) = PathBuilder::from_circle(cx, cy, r) {
        let stroke = Stroke { width: (r * 0.012).max(1.0), ..Stroke::default() };
        pm.stroke_path(&ring, &paint_rgba(f.fg, 30), &stroke, Transform::identity(), None);
    }

    // 60 tick marks: prominent cardinals, medium hours, faint minutes.
    for i in 0..60u32 {
        let angle = (i as f32 / 60.0) * TAU - FRAC_PI_2;
        let (sin, cos) = angle.sin_cos();
        let (inner_frac, width_frac, alpha) = if i % 15 == 0 {
            (0.84, 0.024, 235)
        } else if i % 5 == 0 {
            (0.89, 0.015, 145)
        } else {
            (0.94, 0.007, 42)
        };
        let outer = r * 0.96;
        let inner = r * inner_frac;
        let stroke = Stroke {
            width: (r * width_frac).max(1.0),
            line_cap: LineCap::Round,
            ..Stroke::default()
        };
        stroke_line(
            pm,
            (cx + cos * inner, cy + sin * inner),
            (cx + cos * outer, cy + sin * outer),
            &paint_rgba(f.fg, alpha),
            &stroke,
        );
    }

    if f.ampm_enabled {
        let label = if f.now.hour() < 12 { "AM" } else { "PM" };
        let paint = paint_rgba(f.fg, 140);
        text::draw(
            pm,
            f.face,
            label,
            (cx, cy - r * 0.34 + r * 0.045),
            &TextStyle {
                size: r * 0.125 * style.scale.clamp(0.6, 1.6),
                tracking: 0.24,
                anchor: Anchor::Center,
                paint: &paint,
            },
        );
    }

    match style.seconds {
        SecondsStyle::Digits => {
            let s_str = format!("{:02}", f.second);
            let paint = paint_rgba(f.fg, 175);
            text::draw(
                pm,
                f.face,
                &s_str,
                (cx, cy + r * 0.42 + r * 0.055),
                &TextStyle {
                    size: r * 0.16,
                    tracking: 0.18,
                    anchor: Anchor::Center,
                    paint: &paint,
                },
            );
        }
        SecondsStyle::Flip => {
            let sh = (r * 0.32).max(10.0);
            let sw = sh * 1.18;
            draw_flip_card(
                pm,
                f,
                &FlipCardSpec {
                    origin: (cx - sw / 2.0, cy + r * 0.44 - sh / 2.0),
                    size: (sw, sh),
                    value: f.second,
                    pad_zero: true,
                    flip: f.state.second_flip,
                    cap,
                    corner_badge: None,
                },
            );
        }
        SecondsStyle::Bar | SecondsStyle::Off => {}
    }

    // Hour hand (continuous sweep across the hour).
    let hour_angle = (((f.hour % 12) as f32) + (f.minute as f32 + f.sec_frac / 60.0) / 60.0) / 12.0
        * TAU
        - FRAC_PI_2;
    draw_hand(
        pm,
        (cx, cy),
        &HandSpec {
            angle: hour_angle,
            length: r * 0.50,
            tail: r * 0.11,
            width: (r * 0.050).max(1.5),
            alpha: 240,
        },
        f.fg,
    );

    // Minute hand (continuous sweep across the minute).
    let min_angle = (f.minute as f32 + f.sec_frac / 60.0) / 60.0 * TAU - FRAC_PI_2;
    draw_hand(
        pm,
        (cx, cy),
        &HandSpec {
            angle: min_angle,
            length: r * 0.74,
            tail: r * 0.13,
            width: (r * 0.032).max(1.2),
            alpha: 250,
        },
        f.fg,
    );

    // Continuous mechanical sweep second hand when seconds = Bar.
    if style.seconds == SecondsStyle::Bar {
        let sec_angle = (f.sec_frac / 60.0) * TAU - FRAC_PI_2;
        draw_hand(
            pm,
            (cx, cy),
            &HandSpec {
                angle: sec_angle,
                length: r * 0.82,
                tail: r * 0.22,
                width: (r * 0.014).max(1.0),
                alpha: 215,
            },
            f.fg,
        );
    }

    // Mechanical-style center pivot cap.
    if let Some(cap_path) = PathBuilder::from_circle(cx, cy, (r * 0.048).max(1.5)) {
        pm.fill_path(
            &cap_path,
            &paint_rgba(f.fg, 255),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
    let bg = style.background;
    if let Some(pin) = PathBuilder::from_circle(cx, cy, (r * 0.018).max(0.8)) {
        pm.fill_path(&pin, &paint_rgba(bg, 255), FillRule::Winding, Transform::identity(), None);
    }

    f.draw_labels(pm, cx, top + diameter, cap, &fm);
}

struct HandSpec {
    angle: f32,
    length: f32,
    tail: f32,
    width: f32,
    alpha: u8,
}

fn draw_hand(pm: &mut Pixmap, center: (f32, f32), spec: &HandSpec, fg: [u8; 3]) {
    let (sin, cos) = spec.angle.sin_cos();
    let start = (center.0 - cos * spec.tail, center.1 - sin * spec.tail);
    let end = (center.0 + cos * spec.length, center.1 + sin * spec.length);
    let stroke = Stroke { width: spec.width, line_cap: LineCap::Round, ..Stroke::default() };
    stroke_line(pm, start, end, &paint_rgba(fg, spec.alpha), &stroke);
}

fn render_flip(pm: &mut Pixmap, f: &mut FrameData<'_>) {
    let style = f.style;
    let cap = text::cap_ratio(f.face);
    let card_ratio = 0.88;
    let gap_ratio = 0.12;
    let inline_sec =
        !f.is_timer && style.seconds == SecondsStyle::Flip && style.flip_seconds_inline;
    let sec_scale = 0.58;
    let sec_card_ratio = 1.12;
    let sec_gap_ratio = 0.10;

    let width_units = if inline_sec {
        2.0 * card_ratio + gap_ratio + sec_gap_ratio + sec_scale * sec_card_ratio
    } else {
        2.0 * card_ratio + gap_ratio
    };
    let ch = (f.h * 0.44).min(f.w * 0.84 / width_units);
    let cw = ch * card_ratio;
    let card_gap = ch * gap_ratio;
    let inline_sec_h = ch * sec_scale;
    let inline_sec_w = inline_sec_h * sec_card_ratio;
    let inline_sec_gap = ch * sec_gap_ratio;
    let outer_w = width_units * ch;

    let fm = f.footer_metrics(ch * 0.72, outer_w, cap);
    let bar_h = (ch * 0.016).max(2.0);
    let sec_h = ch * 0.34;
    let sec_w = sec_h * 1.18;
    let gap_clock = ch * 0.16;

    let mut block_h = ch + fm.extra_h;
    if !inline_sec {
        match style.seconds {
            SecondsStyle::Bar => block_h += gap_clock + bar_h,
            SecondsStyle::Digits | SecondsStyle::Flip => block_h += gap_clock + sec_h,
            SecondsStyle::Off => {}
        }
    }

    let (cx, top) = f.anchor(block_h);
    let left = cx - outer_w / 2.0;

    let ampm = f.ampm_enabled.then(|| if f.now.hour() < 12 { "AM" } else { "PM" });

    draw_flip_card(
        pm,
        f,
        &FlipCardSpec {
            origin: (left, top),
            size: (cw, ch),
            value: f.hour,
            pad_zero: !f.ampm_enabled,
            flip: f.state.hour_flip,
            cap,
            corner_badge: ampm,
        },
    );
    draw_flip_card(
        pm,
        f,
        &FlipCardSpec {
            origin: (left + cw + card_gap, top),
            size: (cw, ch),
            value: f.minute,
            pad_zero: true,
            flip: f.state.minute_flip,
            cap,
            corner_badge: None,
        },
    );

    let mut y = top + ch;
    if inline_sec {
        draw_flip_card(
            pm,
            f,
            &FlipCardSpec {
                origin: (left + 2.0 * cw + card_gap + inline_sec_gap, top + ch - inline_sec_h),
                size: (inline_sec_w, inline_sec_h),
                value: f.second,
                pad_zero: true,
                flip: f.state.second_flip,
                cap,
                corner_badge: None,
            },
        );
    } else {
        match style.seconds {
            SecondsStyle::Bar => {
                y += gap_clock;
                draw_seconds_bar(pm, left, left + outer_w, y, bar_h, f.fg, f.sec_frac);
                y += bar_h;
            }
            SecondsStyle::Digits => {
                y += gap_clock;
                let s_str = format!("{:02}", f.second);
                let paint = paint_rgba(f.fg, 205);
                let size = sec_h * 0.78;
                text::draw(
                    pm,
                    f.face,
                    &s_str,
                    (cx, y + sec_h / 2.0 + (size * cap) / 2.0),
                    &TextStyle { size, tracking: 0.22, anchor: Anchor::Center, paint: &paint },
                );
                y += sec_h;
            }
            SecondsStyle::Flip => {
                y += gap_clock;
                draw_flip_card(
                    pm,
                    f,
                    &FlipCardSpec {
                        origin: (cx - sec_w / 2.0, y),
                        size: (sec_w, sec_h),
                        value: f.second,
                        pad_zero: true,
                        flip: f.state.second_flip,
                        cap,
                        corner_badge: None,
                    },
                );
                y += sec_h;
            }
            SecondsStyle::Off => {}
        }
    }

    f.draw_labels(pm, cx, y, cap, &fm);
}

struct CardSpec<'a> {
    face: &'a Face<'static>,
    cap: f32,
}

struct FlipCardSpec {
    origin: (f32, f32),
    size: (f32, f32),
    value: u32,
    pad_zero: bool,
    flip: Option<FlipTransition>,
    cap: f32,
    corner_badge: Option<&'static str>,
}

/// Render a single split-flap card into an isolated pixmap so upper/lower halves
/// can be split cleanly and animated without overlapping rounded-rect artifacts.
fn render_card_pixmap(key: &CardCacheKey, spec: &CardSpec<'_>) -> Option<Pixmap> {
    let (w, h, fg, bg) = (key.w, key.h, key.fg, key.bg);
    let mut card_pm = Pixmap::new(w, h)?;
    let (wf, hf) = (w as f32, h as f32);
    let radius = (hf * 0.085).min(wf * 0.14);
    let mid_y = (h / 2) as usize;

    let top_fill = effective_color(fg, bg, 0.088);
    let bot_fill = effective_color(fg, bg, 0.052);
    let card_path = rounded_rect_path(0.0, 0.0, wf, hf, radius)?;

    // Fill once with top_fill, then subtly darken pixels below the hinge line in place.
    card_pm.fill_path(
        &card_path,
        &paint_rgba(top_fill, 255),
        FillRule::Winding,
        Transform::identity(),
        None,
    );
    let px = card_pm.data_mut();
    for y in mid_y..h as usize {
        let row = y * w as usize * 4;
        for x in 0..w as usize {
            let i = row + x * 4;
            if px[i + 3] > 0 {
                let a = px[i + 3] as f32 / 255.0;
                px[i] = (bot_fill[0] as f32 * a).round() as u8;
                px[i + 1] = (bot_fill[1] as f32 * a).round() as u8;
                px[i + 2] = (bot_fill[2] as f32 * a).round() as u8;
            }
        }
    }

    let border = Stroke { width: (hf * 0.008).max(1.0), ..Stroke::default() };
    card_pm.stroke_path(&card_path, &paint_rgba(fg, 30), &border, Transform::identity(), None);

    if let Some(badge) = key.corner_badge {
        let paint = paint_rgba(fg, 165);
        text::draw(
            &mut card_pm,
            spec.face,
            badge,
            (wf * 0.17, hf * 0.145),
            &TextStyle { size: hf * 0.09, tracking: 0.16, anchor: Anchor::Center, paint: &paint },
        );
    }

    let tracking = 0.02;
    // Size against two digits so single-digit 12-hour hours match the minute card's cap height.
    let ref_w = text::measure(spec.face, "00", 1.0, tracking).max(0.001);
    let unit_w = text::measure(spec.face, &key.label, 1.0, tracking).max(ref_w);
    let font_size = (hf * 0.72).min(wf * 0.84 / unit_w);
    let baseline = hf / 2.0 + (font_size * spec.cap) / 2.0;
    let digit_paint = paint_rgba(fg, 245);
    text::draw(
        &mut card_pm,
        spec.face,
        &key.label,
        (wf / 2.0, baseline),
        &TextStyle { size: font_size, tracking, anchor: Anchor::Center, paint: &digit_paint },
    );
    Some(card_pm)
}

fn copy_rows_into<'a>(
    scratch: &'a mut Option<Pixmap>,
    src: &Pixmap,
    y_start: u32,
    y_end: u32,
) -> Option<&'a mut Pixmap> {
    let h = y_end.saturating_sub(y_start);
    if h == 0 {
        return None;
    }
    let w = src.width();
    let needs_alloc = !matches!(scratch.as_ref(), Some(pm) if pm.width() == w && pm.height() == h);
    if needs_alloc {
        *scratch = Pixmap::new(w, h);
    }
    let dst = scratch.as_mut()?;
    let row_bytes = (w as usize) * 4;
    let start = (y_start as usize) * row_bytes;
    let end = (y_end as usize) * row_bytes;
    dst.data_mut().copy_from_slice(&src.data()[start..end]);
    Some(dst)
}

/// Shade rows `[0..rows]` of a premultiplied pixmap toward `bg` using a per-row brightness factor.
fn shade_rows(pm: &mut Pixmap, rows: usize, bg: [u8; 3], brightness_at: impl Fn(usize) -> f32) {
    let w = pm.width() as usize;
    let limit = rows.min(pm.height() as usize);
    let data = pm.data_mut();
    for y in 0..limit {
        let f = brightness_at(y).clamp(0.0, 1.0);
        let row = y * w * 4;
        for x in 0..w {
            let i = row + x * 4;
            if data[i + 3] > 0 {
                let a = data[i + 3] as f32 / 255.0;
                for c in 0..3 {
                    let unpre = data[i + c] as f32 / a;
                    let shaded = bg[c] as f32 + (unpre - bg[c] as f32) * f;
                    data[i + c] = (shaded * a).round().clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
}

/// Blit a pixmap half with bilinear filtering and anti-aliased outer edges so
/// subpixel drift doesn't snap card borders by whole pixels (`Pixmap::draw_pixmap`
/// sets `anti_alias: false` internally).
fn draw_pixmap_aa(pm: &mut Pixmap, half: &Pixmap, transform: Transform) {
    let Some(rect) =
        tiny_skia::Rect::from_xywh(0.0, 0.0, half.width() as f32, half.height() as f32)
    else {
        return;
    };
    let paint = Paint {
        shader: tiny_skia::Pattern::new(
            half.as_ref(),
            tiny_skia::SpreadMode::Pad,
            tiny_skia::FilterQuality::Bilinear,
            1.0,
            Transform::identity(),
        ),
        anti_alias: true,
        ..Paint::default()
    };
    pm.fill_rect(rect, &paint, transform, None);
}

#[allow(clippy::too_many_arguments)]
fn draw_flip_halves(
    pm: &mut Pixmap,
    to_pm: &Pixmap,
    from_pm: Option<&Pixmap>,
    scratch: &mut Option<Pixmap>,
    card: &FlipCardSpec,
    cw: u32,
    ch: u32,
    active_flip: Option<FlipTransition>,
    fg: [u8; 3],
    bg: [u8; 3],
) {
    let (x, y) = card.origin;
    let mid_y = ch / 2;
    let gap = ((ch as f32 * 0.022).round() as u32).max(2);
    let top_end = mid_y.saturating_sub(gap / 2);
    let bot_start = (mid_y + gap.div_ceil(2)).min(ch);

    // 1. Static upper half shows the new value (revealed as old top flap folds away).
    if let Some(top_half) = copy_rows_into(scratch, to_pm, 0, top_end) {
        draw_pixmap_aa(pm, top_half, Transform::from_translate(x, y));
    }

    // 2. Static lower half shows the old value during the flip, or the new value at rest.
    let bot_src = from_pm.unwrap_or(to_pm);
    if let Some(bot_half) = copy_rows_into(scratch, bot_src, bot_start, ch) {
        if let Some(fl) = active_flip {
            let p = fl.progress.clamp(0.0, 1.0);
            let bot_h = (ch - bot_start) as f32;
            let (shadow_h, alpha) = if p < 0.5 {
                let t = p * 2.0;
                ((bot_h * (0.18 + 0.55 * t)).max(1.0), (115.0 * t).round() as u8)
            } else {
                let t = (p - 0.5) * 2.0;
                let eased = 1.0 - (1.0 - t).powf(2.4);
                (
                    (bot_h * (0.75 * (1.0 - eased) + 0.05)).max(1.0),
                    (130.0 * (1.0 - eased)).round() as u8,
                )
            };
            if alpha > 0 {
                let rows = (shadow_h.round() as usize).min(bot_half.height() as usize);
                let strength = alpha as f32 / 255.0;
                shade_rows(bot_half, rows, bg, |sy| {
                    1.0 - strength * (1.0 - sy as f32 / rows.max(1) as f32)
                });
            }
        }
        draw_pixmap_aa(pm, bot_half, Transform::from_translate(x, y + bot_start as f32));
    }

    // 3. Moving physical flap (0..0.5: old top folds down; 0.5..1.0: new bottom swings flat).
    if let (Some(fl), Some(from_pm)) = (active_flip, from_pm) {
        let p = fl.progress.clamp(0.0, 1.0);
        let hinge_y = y + mid_y as f32;
        if p < 0.5 {
            let t = p * 2.0;
            let scale_y = (t * FRAC_PI_2).cos().max(0.02);
            if let Some(flap) = copy_rows_into(scratch, from_pm, 0, top_end) {
                let rows = flap.height() as usize;
                shade_rows(flap, rows, bg, |_| 0.42 + 0.58 * scale_y);
                let top_y = hinge_y - (gap / 2) as f32 - (top_end as f32 * scale_y);
                let ts = Transform::from_scale(1.0, scale_y).post_translate(x, top_y);
                draw_pixmap_aa(pm, flap, ts);
            }
        } else {
            let t = (p - 0.5) * 2.0;
            let eased = 1.0 - (1.0 - t).powf(2.4);
            let scale_y = eased.max(0.02);
            if let Some(flap) = copy_rows_into(scratch, to_pm, bot_start, ch) {
                let rows = flap.height() as usize;
                shade_rows(flap, rows, bg, |_| 0.48 + 0.52 * eased);
                let bot_y = y + bot_start as f32;
                let ts = Transform::from_scale(1.0, scale_y).post_translate(x, bot_y);
                draw_pixmap_aa(pm, flap, ts);
            }
        }
    }

    // 4. Tiny mechanical hinge pins anchoring left and right card edges.
    let pin_w = (cw as f32 * 0.024).max(2.0);
    let pin_h = (ch as f32 * 0.072).max(3.0);
    let pin_stroke = Stroke { width: pin_w, line_cap: LineCap::Round, ..Stroke::default() };
    let pin_paint = paint_rgba(fg, 40);
    let mid_yf = y + mid_y as f32;
    stroke_line(
        pm,
        (x + pin_w * 0.9, mid_yf - pin_h / 2.0),
        (x + pin_w * 0.9, mid_yf + pin_h / 2.0),
        &pin_paint,
        &pin_stroke,
    );
    stroke_line(
        pm,
        (x + cw as f32 - pin_w * 0.9, mid_yf - pin_h / 2.0),
        (x + cw as f32 - pin_w * 0.9, mid_yf + pin_h / 2.0),
        &pin_paint,
        &pin_stroke,
    );
}

fn draw_flip_card(pm: &mut Pixmap, f: &mut FrameData<'_>, card: &FlipCardSpec) {
    let cw = card.size.0.round().max(4.0) as u32;
    let ch = card.size.1.round().max(4.0) as u32;
    let (fg, bg) = (f.fg, f.style.background);
    let card_spec = CardSpec { face: f.face, cap: card.cap };
    let fmt_val = |v: u32| if card.pad_zero { format!("{v:02}") } else { format!("{v}") };
    let make_key = |v: u32| CardCacheKey {
        w: cw,
        h: ch,
        label: fmt_val(v),
        fg,
        bg,
        corner_badge: card.corner_badge,
    };

    let to_key = make_key(card.value);
    let active_flip =
        card.flip.filter(|fl| fl.from != card.value && fl.progress >= 0.0 && fl.progress < 1.0);
    let from_key = active_flip.map(|fl| make_key(fl.from));

    if let Some(cache) = f.card_cache.as_deref_mut() {
        let Some(to_idx) = cache.ensure_card(to_key.clone(), &card_spec) else { return };
        if let Some(fk) = from_key.as_ref() {
            let _ = cache.ensure_card(fk.clone(), &card_spec);
        }
        // Re-locate `to` and `from` indices after both insertions so eviction can't shift them.
        let to_pos = cache.flip_cards.iter().position(|(k, _)| k == &to_key).unwrap_or(to_idx);
        let from_pos =
            from_key.as_ref().and_then(|fk| cache.flip_cards.iter().position(|(k, _)| k == fk));
        let cards = &cache.flip_cards;
        let to_pm = &cards[to_pos].1;
        let from_pm = from_pos.map(|idx| &cards[idx].1);
        draw_flip_halves(
            pm,
            to_pm,
            from_pm,
            &mut cache.flip_scratch,
            card,
            cw,
            ch,
            active_flip,
            fg,
            bg,
        );
    } else {
        let Some(to_pm) = render_card_pixmap(&to_key, &card_spec) else { return };
        let from_pm = from_key.and_then(|fk| render_card_pixmap(&fk, &card_spec));
        let mut scratch = None;
        draw_flip_halves(
            pm,
            &to_pm,
            from_pm.as_ref(),
            &mut scratch,
            card,
            cw,
            ch,
            active_flip,
            fg,
            bg,
        );
    }
}

fn rounded_rect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<tiny_skia::Path> {
    let r = r.max(0.0).min(w / 2.0).min(h / 2.0);
    let k = 0.552_284_8 * r;
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    pb.finish()
}

/// Shear about the horizontal line `y = yc`: tops lean right, bottoms lean left.
fn skew_transform(skew: f32, yc: f32) -> Transform {
    Transform::from_row(1.0, 0.0, -skew, 1.0, skew * yc, 0.0)
}

fn paint_rgba(color: [u8; 3], alpha: u8) -> Paint<'static> {
    let mut p = Paint::default();
    p.set_color_rgba8(color[0], color[1], color[2], alpha);
    p.anti_alias = true;
    p
}

fn stroke_line(pm: &mut Pixmap, a: (f32, f32), b: (f32, f32), paint: &Paint, stroke: &Stroke) {
    let mut pb = PathBuilder::new();
    pb.move_to(a.0, a.1);
    pb.line_to(b.0, b.1);
    if let Some(path) = pb.finish() {
        pm.stroke_path(&path, paint, stroke, Transform::identity(), None);
    }
}

fn build_digit_paths(h: f32) -> [Option<tiny_skia::Path>; 7] {
    let w = DIGIT_W * h;
    let t = THICKNESS * h;
    let g = t * 0.8;
    let (x0, x1) = (0.0, w);
    let (y0, ym, y2) = (0.0, h / 2.0, h);
    let lines: [((f32, f32), (f32, f32)); 7] = [
        ((x0 + g, y0), (x1 - g, y0)),
        ((x1, y0 + g), (x1, ym - g)),
        ((x1, ym + g), (x1, y2 - g)),
        ((x0 + g, y2), (x1 - g, y2)),
        ((x0, ym + g), (x0, y2 - g)),
        ((x0, y0 + g), (x0, ym - g)),
        ((x0 + g, ym), (x1 - g, ym)),
    ];
    lines.map(|((ax, ay), (bx, by))| {
        let mut pb = PathBuilder::new();
        pb.move_to(ax, ay);
        pb.line_to(bx, by);
        pb.finish()
    })
}

/// Draw a single seven-segment digit with its top-left at `origin` and height `h`.
/// `None` draws only the dim "unlit" segments (used for a blank leading hour digit).
#[allow(clippy::too_many_arguments)]
fn draw_digit(
    pm: &mut Pixmap,
    origin: (f32, f32),
    h: f32,
    digit: Option<u8>,
    color: [u8; 3],
    ts: Transform,
    glow: bool,
    cache: &mut Option<&mut RenderCache>,
) {
    let t = THICKNESS * h;
    let mask = digit.map_or(0, |d| SEGMENTS[(d % 10) as usize]);
    let ghost = paint_rgba(color, GHOST_ALPHA);
    let core = paint_rgba(color, 255);
    let stroke_w = |width: f32| Stroke { width, line_cap: LineCap::Round, ..Stroke::default() };
    let core_stroke = stroke_w(t);
    let digit_ts = Transform::from_translate(origin.0, origin.1).post_concat(ts);

    let owned_paths;
    let paths: &[Option<tiny_skia::Path>; 7] = if let Some(c) = cache.as_deref_mut() {
        c.seg_paths(h)
    } else {
        owned_paths = build_digit_paths(h);
        &owned_paths
    };

    // 1. dim "unlit" segments (skip lit ones so they aren't drawn twice)
    for (bit, path) in paths.iter().enumerate() {
        if let (true, Some(path)) = (mask & (1 << bit) == 0, path) {
            pm.stroke_path(path, &ghost, &core_stroke, digit_ts, None);
        }
    }
    // 2. glow: a few wide, faint strokes under the lit segments
    if glow {
        let glow_paint = paint_rgba(color, GLOW_ALPHA);
        for mult in GLOW_STEPS {
            let stroke = stroke_w(t * mult);
            for (bit, path) in paths.iter().enumerate() {
                if let (true, Some(path)) = (mask & (1 << bit) != 0, path) {
                    pm.stroke_path(path, &glow_paint, &stroke, digit_ts, None);
                }
            }
        }
    }
    // 3. lit segments
    for (bit, path) in paths.iter().enumerate() {
        if let (true, Some(path)) = (mask & (1 << bit) != 0, path) {
            pm.stroke_path(path, &core, &core_stroke, digit_ts, None);
        }
    }
}

/// Two dots, centred horizontally on `origin.0`. `alpha` controls pulse brightness.
fn draw_colon(
    pm: &mut Pixmap,
    origin: (f32, f32),
    h: f32,
    color: [u8; 3],
    ts: Transform,
    glow: bool,
    alpha: u8,
) {
    let (cx, y) = origin;
    let r = THICKNESS * h * 0.62;
    let core = paint_rgba(color, alpha);
    let glow_alpha = ((GLOW_ALPHA as f32) * (alpha as f32 / 255.0)).round() as u8;
    let glow_paint = paint_rgba(color, glow_alpha);
    for frac in [0.30_f32, 0.70] {
        let cy = y + h * frac;
        if glow && glow_alpha > 0 {
            for mult in GLOW_STEPS {
                if let Some(path) = PathBuilder::from_circle(cx, cy, r * mult * 1.1) {
                    pm.fill_path(&path, &glow_paint, FillRule::Winding, ts, None);
                }
            }
        }
        if let Some(path) = PathBuilder::from_circle(cx, cy, r) {
            pm.fill_path(&path, &core, FillRule::Winding, ts, None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_colors() {
        assert_eq!(parse_color("#ffb000").unwrap(), [0xff, 0xb0, 0x00]);
        assert_eq!(parse_color("00ff7f").unwrap(), [0x00, 0xff, 0x7f]);
        assert_eq!(parse_color("Amber").unwrap(), [0xff, 0xb0, 0x00]);
        assert!(parse_color("##ffb000").is_err());
        assert!(parse_color("+1+2+3").is_err());
        assert!(parse_color("#fff").is_err());
        assert!(parse_color("#gggggg").is_err());
    }

    #[test]
    fn validates_date_formats() {
        assert!(validate_date_format("%A %-d %B").is_ok());
        assert!(validate_date_format("").is_ok());
        assert!(validate_date_format("%Q%").is_err());
    }

    #[test]
    fn empty_date_format_matches_no_date() {
        let when = parse_local_datetime("2026-12-24 00:05:30").unwrap();
        let mut with_none = Pixmap::new(640, 360).unwrap();
        let mut with_empty = Pixmap::new(640, 360).unwrap();
        let base = ClockStyle { drift: false, date_format: None, ..ClockStyle::default() };
        let empty = ClockStyle { date_format: Some("   ".to_string()), ..base.clone() };
        render(&mut with_none, when, &base);
        render(&mut with_empty, when, &empty);
        assert_eq!(with_none.data(), with_empty.data());
    }

    #[test]
    fn text_measure_handles_empty_and_non_empty() {
        let face = text::font();
        assert_eq!(text::measure(&face, "", 24.0, 0.3), 0.0);
        assert!(text::measure(&face, "AM", 24.0, 0.2) > 0.0);
    }

    #[test]
    fn parses_preview_time() {
        assert!(parse_local_datetime("2026-12-24 21:08:30").is_ok());
        assert!(parse_local_datetime("tomorrow").is_err());
    }

    #[test]
    fn parses_brightness_and_night_hours() {
        assert_eq!(parse_brightness("0.5").unwrap(), 0.5);
        assert_eq!(parse_brightness("1").unwrap(), 1.0);
        assert!(parse_brightness("0.01").is_err());
        assert!(parse_brightness("1.5").is_err());
        assert!(parse_brightness("NaN").is_err());

        let wrap = parse_night_hours("22:00-07:00").unwrap();
        let late = parse_local_datetime("2026-12-24 23:30:00").unwrap();
        let early = parse_local_datetime("2026-12-24 06:59:00").unwrap();
        let day = parse_local_datetime("2026-12-24 07:00:00").unwrap();
        assert!(wrap.contains(&late));
        assert!(wrap.contains(&early));
        assert!(!wrap.contains(&day));

        let same_day = parse_night_hours("01:00-05:00").unwrap();
        assert!(same_day.contains(&parse_local_datetime("2026-12-24 02:00:00").unwrap()));
        assert!(!same_day.contains(&late));

        assert!(parse_night_hours("25:00-07:00").is_err());
        assert!(parse_night_hours("22:00").is_err());
    }

    #[test]
    fn dims_toward_background() {
        assert_eq!(effective_color([200, 100, 0], [0, 0, 0], 0.5), [100, 50, 0]);
        assert_eq!(effective_color([200, 100, 50], [20, 20, 50], 0.0), [20, 20, 50]);
        assert_eq!(effective_color([200, 100, 50], [20, 20, 50], 1.0), [200, 100, 50]);
    }

    #[test]
    fn renders_every_option_combination_on_odd_sizes() {
        let now = Local::now();
        for face in [ClockFace::SevenSeg, ClockFace::Minimal, ClockFace::Analog, ClockFace::Flip] {
            for (w, h) in [(1, 1), (10, 10), (300, 2000), (1280, 720)] {
                for seconds in
                    [SecondsStyle::Bar, SecondsStyle::Digits, SecondsStyle::Flip, SecondsStyle::Off]
                {
                    for twelve_hour in [false, true] {
                        for date in [None, Some(DEFAULT_DATE_FORMAT.to_string())] {
                            let style = ClockStyle {
                                face,
                                seconds,
                                twelve_hour,
                                show_battery: true,
                                date_format: date,
                                ..ClockStyle::default()
                            };
                            let mut pm = Pixmap::new(w, h).unwrap();
                            render_frame(&mut pm, now, &style, 0.75, Some("82% · CHARGING"));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn analog_and_flip_render_distinct_non_blank_frames() {
        let when = parse_local_datetime("2026-12-24 21:47:42").unwrap();
        let mut analog = Pixmap::new(640, 360).unwrap();
        let mut flip = Pixmap::new(640, 360).unwrap();
        let mut blank = Pixmap::new(640, 360).unwrap();
        blank.fill(Color::from_rgba8(0, 0, 0, 255));

        render(
            &mut analog,
            when,
            &ClockStyle { face: ClockFace::Analog, drift: false, ..ClockStyle::default() },
        );
        render(
            &mut flip,
            when,
            &ClockStyle { face: ClockFace::Flip, drift: false, ..ClockStyle::default() },
        );
        assert_ne!(analog.data(), blank.data());
        assert_ne!(flip.data(), blank.data());
        assert_ne!(analog.data(), flip.data());
    }

    #[test]
    fn flip_animation_produces_distinct_mid_transition_frames() {
        let when = parse_local_datetime("2026-12-24 21:47:42").unwrap();
        let style = ClockStyle {
            face: ClockFace::Flip,
            seconds: SecondsStyle::Flip,
            drift: false,
            ..ClockStyle::default()
        };
        let mut frames = Vec::new();
        for p in [0.0_f32, 0.25, 0.5, 0.75, 1.0] {
            let mut pm = Pixmap::new(640, 360).unwrap();
            let mut rs = RenderState::steady(when, 1.0);
            rs.minute_flip = Some(FlipTransition { from: 46, progress: p });
            rs.second_flip = Some(FlipTransition { from: 41, progress: p });
            render_frame_animated(&mut pm, when, &style, &rs, None);
            frames.push(pm.data().to_vec());
        }
        assert_ne!(frames[0], frames[1]);
        assert_ne!(frames[1], frames[2]);
        assert_ne!(frames[2], frames[3]);
        assert_ne!(frames[3], frames[4]);
        assert_ne!(frames[0], frames[4]);
    }

    #[test]
    fn steady_render_is_horizontally_centered_even_with_drift_enabled() {
        let when = parse_local_datetime("2026-12-24 21:47:42").unwrap();
        for face in [ClockFace::SevenSeg, ClockFace::Minimal, ClockFace::Analog, ClockFace::Flip] {
            let style = ClockStyle { face, drift: true, ..ClockStyle::default() };
            let mut pm = Pixmap::new(800, 450).unwrap();
            render(&mut pm, when, &style);
            let data = pm.data();
            let (mut min_x, mut max_x) = (800usize, 0usize);
            for y in 0..450usize {
                for x in 0..800usize {
                    let i = (y * 800 + x) * 4;
                    if data[i] > 4 || data[i + 1] > 4 || data[i + 2] > 4 {
                        min_x = min_x.min(x);
                        max_x = max_x.max(x);
                    }
                }
            }
            let center_err = ((min_x + max_x) as f32 / 2.0 - 399.5).abs();
            assert!(center_err <= 1.0, "{:?} off-center by {center_err} px", face);
        }
    }

    #[test]
    fn flip_card_cache_reuses_entries_and_matches_uncached_output() {
        let when = parse_local_datetime("2026-12-24 21:47:42").unwrap();
        let style = ClockStyle {
            face: ClockFace::Flip,
            seconds: SecondsStyle::Flip,
            drift: false,
            ..ClockStyle::default()
        };
        let mut rs = RenderState::steady(when, 1.0);
        rs.second_flip = Some(FlipTransition { from: 41, progress: 0.35 });

        let mut uncached = Pixmap::new(640, 360).unwrap();
        let mut cached = Pixmap::new(640, 360).unwrap();
        let mut cache = RenderCache::default();

        render_frame_animated(&mut uncached, when, &style, &rs, None);
        render_frame_with_cache(&mut cached, when, &style, &rs, None, &mut cache);
        assert_eq!(cached.data(), uncached.data());
        assert_eq!(cache.flip_cards.len(), 4);

        render_frame_with_cache(&mut cached, when, &style, &rs, None, &mut cache);
        assert_eq!(cache.flip_cards.len(), 4);
        assert_eq!(cached.data(), uncached.data());
    }

    #[test]
    fn parses_durations_scale_and_drift_amount() {
        assert_eq!(parse_duration("90").unwrap(), 90);
        assert_eq!(parse_duration("90s").unwrap(), 90);
        assert_eq!(parse_duration("25m").unwrap(), 1500);
        assert_eq!(parse_duration("1h30m").unwrap(), 5400);
        assert_eq!(parse_duration("05:30").unwrap(), 330);
        assert_eq!(parse_duration("01:02:03").unwrap(), 3723);
        assert!(parse_duration("0").is_err());
        assert!(parse_duration("12x").is_err());
        assert_eq!(parse_scale("1.25").unwrap(), 1.25);
        assert!(parse_scale("0.2").is_err());
        assert_eq!(parse_drift_amount("0.04").unwrap(), 0.04);
        assert!(parse_drift_amount("0.5").is_err());
    }

    #[test]
    fn inline_flip_seconds_and_stars_and_timer_render_cleanly() {
        let when = parse_local_datetime("2026-12-24 21:47:42").unwrap();
        let mut inline = Pixmap::new(800, 450).unwrap();
        let mut stacked = Pixmap::new(800, 450).unwrap();
        let base = ClockStyle {
            face: ClockFace::Flip,
            seconds: SecondsStyle::Flip,
            drift: false,
            ambient: AmbientMode::Stars,
            ..ClockStyle::default()
        };
        render(&mut stacked, when, &base);
        render(&mut inline, when, &ClockStyle { flip_seconds_inline: true, ..base });
        assert_ne!(inline.data(), stacked.data());

        let mut timer = Pixmap::new(800, 450).unwrap();
        render(&mut timer, when, &ClockStyle { timer_secs: Some(1500), ..ClockStyle::default() });
        let mut normal = Pixmap::new(800, 450).unwrap();
        render(&mut normal, when, &ClockStyle::default());
        assert_ne!(timer.data(), normal.data());
    }

    #[test]
    fn theme_presets_apply_expected_faces() {
        let mut s = ClockStyle::default();
        Theme::Airport.apply(&mut s);
        assert_eq!(s.face, ClockFace::Flip);
        assert_eq!(s.seconds, SecondsStyle::Flip);
        assert!(s.flip_seconds_inline);

        Theme::Nightstand.apply(&mut s);
        assert_eq!(s.face, ClockFace::Analog);
        assert_eq!(s.night_color, Some([0xff, 0x3b, 0x30]));
    }

    #[test]
    fn seg_path_cache_holds_main_and_seconds_heights() {
        let mut cache = RenderCache::default();
        let _ = cache.seg_paths(120.0);
        let _ = cache.seg_paths(31.2);
        assert_eq!(cache.seg_paths.iter().filter(|s| s.is_some()).count(), 2);
        assert_eq!(cache.seg_paths[0].as_ref().unwrap().0, 120.0_f32.to_bits());
        assert_eq!(cache.seg_paths[1].as_ref().unwrap().0, 31.2_f32.to_bits());
        // Looking up either cached height does not evict the other.
        let _ = cache.seg_paths(120.0);
        assert_eq!(cache.seg_paths[0].as_ref().unwrap().0, 120.0_f32.to_bits());
        assert_eq!(cache.seg_paths[1].as_ref().unwrap().0, 31.2_f32.to_bits());
    }

    #[test]
    fn flip_blit_smooths_fractional_offsets() {
        let mut src = Pixmap::new(10, 10).unwrap();
        src.fill(Color::from_rgba8(255, 255, 255, 255));
        let mut dst = Pixmap::new(20, 20).unwrap();
        dst.fill(Color::from_rgba8(0, 0, 0, 255));
        draw_pixmap_aa(&mut dst, &src, Transform::from_translate(5.5, 5.0));
        // Leading edge at x = 5 should be partially covered rather than snapping to 0 or 255.
        let idx = (10 * 20 + 5) * 4;
        let r = dst.data()[idx];
        assert!(r > 40 && r < 220, "expected anti-aliased edge pixel, got {r}");
    }
}
