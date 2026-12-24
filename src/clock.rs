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
    /// Small seven-segment digits under the clock.
    Digits,
    /// Don't show seconds.
    Off,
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
    /// Local time window for `night_dim`.
    pub night_hours: NightHours,
    pub seconds: SecondsStyle,
    /// 12-hour clock (with an AM/PM label) instead of 24-hour.
    pub twelve_hour: bool,
    /// Slowly move the clock around to reduce burn-in on OLED panels.
    pub drift: bool,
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
}

impl Default for ClockStyle {
    fn default() -> Self {
        Self {
            face: ClockFace::SevenSeg,
            color: [0xff, 0xb0, 0x00], // amber
            background: [0, 0, 0],
            brightness: 1.0,
            night_dim: None,
            night_hours: NightHours::default(),
            seconds: SecondsStyle::Bar,
            twelve_hour: false,
            drift: true,
            glow: true,
            slant: true,
            pulse_colon: true,
            fade: true,
            show_battery: false,
            date_format: Some(DEFAULT_DATE_FORMAT.to_string()),
            lang: locale::system_lang(),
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

/// Parse a brightness multiplier in `0.05..=1.0`.
pub fn parse_brightness(s: &str) -> Result<f32, String> {
    let v: f32 =
        s.trim().parse().map_err(|_| format!("expected a number in 0.05..=1.0, got '{s}'"))?;
    if !v.is_finite() || !(0.05..=1.0).contains(&v) {
        return Err(format!("brightness must be between 0.05 and 1.0, got '{s}'"));
    }
    Ok(v)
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
/// * `fade`    – fade-in factor in `0.0..=1.0`
/// * `battery` – optional preformatted battery label (e.g. `"82% · CHARGING"`)
pub fn render_frame(
    pm: &mut Pixmap,
    now: DateTime<Local>,
    style: &ClockStyle,
    fade: f32,
    battery: Option<&str>,
) {
    let bg = style.background;
    pm.fill(Color::from_rgba8(bg[0], bg[1], bg[2], 255));

    let (w, h) = (pm.width() as f32, pm.height() as f32);
    if w < 8.0 || h < 8.0 {
        return;
    }

    let night = style.night_dim.filter(|_| style.night_hours.contains(&now)).unwrap_or(1.0);
    let fg = effective_color(style.color, bg, style.brightness * night * fade);

    let face = text::font();
    let hour = if style.twelve_hour {
        match now.hour() % 12 {
            0 => 12,
            x => x,
        }
    } else {
        now.hour()
    };
    let minute = now.minute();
    let second = now.second();

    let date = style
        .date_format
        .as_deref()
        .map(|fmt| locale::format_date(&now, fmt, &style.lang))
        .filter(|s| !s.trim().is_empty());
    let battery = if style.show_battery { battery.filter(|s| !s.trim().is_empty()) } else { None };

    let frame =
        FrameData { w, h, now, hour, minute, second, fg, date, battery, face: &face, style };
    match style.face {
        ClockFace::SevenSeg => render_seven_seg(pm, &frame),
        ClockFace::Minimal => render_minimal(pm, &frame),
        ClockFace::Analog => render_analog(pm, &frame),
        ClockFace::Flip => render_flip(pm, &frame),
    }
}

struct FrameData<'a> {
    w: f32,
    h: f32,
    now: DateTime<Local>,
    hour: u32,
    minute: u32,
    second: u32,
    fg: [u8; 3],
    date: Option<String>,
    battery: Option<&'a str>,
    face: &'a Face<'static>,
    style: &'a ClockStyle,
}

impl FrameData<'_> {
    fn anchor(&self, block_h: f32) -> (f32, f32) {
        let mut cx = self.w / 2.0;
        let mut top = (self.h - block_h) / 2.0;
        if self.style.drift {
            let m = (self.now.hour() * 60 + self.minute) as f32;
            cx += (m * 0.91).sin() * self.w * 0.04;
            top += (m * 0.57).cos() * self.h * 0.04;
        }
        (cx, top)
    }

    fn footer_metrics(&self, dh: f32, outer_w: f32, cap: f32) -> FooterMetrics {
        let tracking = 0.30;
        let date_size = self.date.as_deref().map_or(0.0, |d| {
            let unit = text::measure(self.face, d, 1.0, tracking).max(0.001);
            (dh * 0.125).min(outer_w / unit)
        });
        let bat_tracking = 0.25;
        let bat_size = self.battery.map_or(0.0, |b| {
            let unit = text::measure(self.face, b, 1.0, bat_tracking).max(0.001);
            (dh * 0.095).min(outer_w / unit)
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

fn draw_seconds_bar(pm: &mut Pixmap, x0: f32, x1: f32, y: f32, bar_h: f32, fg: [u8; 3], sec: u32) {
    let r = bar_h / 2.0;
    let (a, b) = (x0 + r, x1 - r);
    let cy = y + r;
    let stroke = Stroke { width: bar_h, line_cap: LineCap::Round, ..Stroke::default() };
    stroke_line(pm, (a, cy), (b, cy), &paint_rgba(fg, BAR_TRACK_ALPHA), &stroke);
    if sec > 0 {
        let fill_to = a + (b - a) * sec as f32 / 60.0;
        stroke_line(pm, (a, cy), (fill_to, cy), &paint_rgba(fg, 215), &stroke);
    }
}

fn render_seven_seg(pm: &mut Pixmap, f: &FrameData<'_>) {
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
    let gap_clock = dh * 0.24;

    let mut block_h = dh + fm.extra_h;
    match style.seconds {
        SecondsStyle::Bar => block_h += gap_clock + bar_h,
        SecondsStyle::Digits => block_h += gap_clock + sec_h + t,
        SecondsStyle::Off => {}
    }

    let (cx, top) = f.anchor(block_h);
    let left = cx - grid_w / 2.0;

    let yc = top + dh / 2.0;
    let ts = skew_transform(skew, yc);
    let lead = if style.twelve_hour && f.hour < 10 { None } else { Some((f.hour / 10) as u8) };
    let digits =
        [lead, Some((f.hour % 10) as u8), Some((f.minute / 10) as u8), Some((f.minute % 10) as u8)];

    let mut x = left;
    for (i, d) in digits.iter().enumerate() {
        draw_digit(pm, (x, top), dh, *d, f.fg, ts, style.glow);
        x += (DIGIT_W + GAP) * dh;
        if i == 1 {
            let on = !style.pulse_colon || f.second % 2 == 0;
            draw_colon(pm, (x + COLON_W * dh / 2.0, top), dh, f.fg, ts, style.glow, on);
            x += (COLON_W + GAP) * dh;
        }
    }

    if style.twelve_hour {
        let label = if f.now.hour() < 12 { "AM" } else { "PM" };
        let paint = paint_rgba(f.fg, 150);
        text::draw(
            pm,
            f.face,
            label,
            (left + grid_w + t / 2.0, top - dh * 0.10),
            &TextStyle { size: dh * 0.11, tracking: 0.2, anchor: Anchor::Right, paint: &paint },
        );
    }

    let mut y = top + dh;
    match style.seconds {
        SecondsStyle::Bar => {
            y += gap_clock;
            draw_seconds_bar(pm, left - t / 2.0, left + grid_w + t / 2.0, y, bar_h, f.fg, f.second);
            y += bar_h;
        }
        SecondsStyle::Digits => {
            y += gap_clock;
            let sw = (2.0 * DIGIT_W + GAP) * sec_h;
            let sx = cx - sw / 2.0;
            let ts = skew_transform(skew, y + sec_h / 2.0);
            draw_digit(pm, (sx, y), sec_h, Some((f.second / 10) as u8), f.fg, ts, false);
            let nx = sx + (DIGIT_W + GAP) * sec_h;
            draw_digit(pm, (nx, y), sec_h, Some((f.second % 10) as u8), f.fg, ts, false);
            y += sec_h + t;
        }
        SecondsStyle::Off => {}
    }

    f.draw_labels(pm, cx, y, cap, &fm);
}

fn render_minimal(pm: &mut Pixmap, f: &FrameData<'_>) {
    let style = f.style;
    let cap = text::cap_ratio(f.face);
    let tracking = 0.04;

    let h_str = if style.twelve_hour { format!("{}", f.hour) } else { format!("{:02}", f.hour) };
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
    let gap_clock = cap_h * 0.22;

    let mut block_h = cap_h + fm.extra_h;
    match style.seconds {
        SecondsStyle::Bar => block_h += gap_clock + bar_h,
        SecondsStyle::Digits => block_h += gap_clock + sec_size * cap,
        SecondsStyle::Off => {}
    }

    let (cx, top) = f.anchor(block_h);
    let left = cx - outer_w / 2.0;
    let baseline = top + cap_h;

    let hw = text::measure(f.face, &h_str, main_size, tracking);
    let cw = text::measure(f.face, ":", main_size, tracking);
    let gap = tracking * main_size;

    let solid = paint_rgba(f.fg, 245);
    let colon_alpha = if !style.pulse_colon || f.second % 2 == 0 { 245 } else { COLON_DIM_ALPHA };
    let colon_paint = paint_rgba(f.fg, colon_alpha);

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

    if style.twelve_hour {
        let label = if f.now.hour() < 12 { "AM" } else { "PM" };
        let paint = paint_rgba(f.fg, 150);
        text::draw(
            pm,
            f.face,
            label,
            (right_x, top - cap_h * 0.08),
            &TextStyle { size: cap_h * 0.12, tracking: 0.2, anchor: Anchor::Right, paint: &paint },
        );
    }

    let mut y = top + cap_h;
    match style.seconds {
        SecondsStyle::Bar => {
            y += gap_clock;
            draw_seconds_bar(pm, left, right_x, y, bar_h, f.fg, f.second);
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
        SecondsStyle::Off => {}
    }

    f.draw_labels(pm, cx, y, cap, &fm);
}

fn render_analog(pm: &mut Pixmap, f: &FrameData<'_>) {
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

    if style.twelve_hour {
        let label = if f.now.hour() < 12 { "AM" } else { "PM" };
        let paint = paint_rgba(f.fg, 140);
        text::draw(
            pm,
            f.face,
            label,
            (cx, cy - r * 0.34 + r * 0.045),
            &TextStyle { size: r * 0.125, tracking: 0.24, anchor: Anchor::Center, paint: &paint },
        );
    }

    if style.seconds == SecondsStyle::Digits {
        let s_str = format!("{:02}", f.second);
        let paint = paint_rgba(f.fg, 175);
        text::draw(
            pm,
            f.face,
            &s_str,
            (cx, cy + r * 0.42 + r * 0.055),
            &TextStyle { size: r * 0.16, tracking: 0.18, anchor: Anchor::Center, paint: &paint },
        );
    }

    // Hour hand (continuous sweep across the hour).
    let hour_angle = (((f.hour % 12) as f32) + f.minute as f32 / 60.0) / 12.0 * TAU - FRAC_PI_2;
    draw_hand(pm, (cx, cy), hour_angle, r * 0.50, r * 0.11, (r * 0.050).max(1.5), f.fg, 240);

    // Minute hand (continuous sweep across the minute).
    let min_angle = (f.minute as f32 + f.second as f32 / 60.0) / 60.0 * TAU - FRAC_PI_2;
    draw_hand(pm, (cx, cy), min_angle, r * 0.74, r * 0.13, (r * 0.032).max(1.2), f.fg, 250);

    // Thin sweep second hand when seconds = Bar.
    if style.seconds == SecondsStyle::Bar {
        let sec_angle = (f.second as f32 / 60.0) * TAU - FRAC_PI_2;
        draw_hand(pm, (cx, cy), sec_angle, r * 0.82, r * 0.22, (r * 0.014).max(1.0), f.fg, 215);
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

#[allow(clippy::too_many_arguments)]
fn draw_hand(
    pm: &mut Pixmap,
    center: (f32, f32),
    angle: f32,
    length: f32,
    tail: f32,
    width: f32,
    fg: [u8; 3],
    alpha: u8,
) {
    let (sin, cos) = angle.sin_cos();
    let start = (center.0 - cos * tail, center.1 - sin * tail);
    let end = (center.0 + cos * length, center.1 + sin * length);
    let stroke = Stroke { width, line_cap: LineCap::Round, ..Stroke::default() };
    stroke_line(pm, start, end, &paint_rgba(fg, alpha), &stroke);
}

fn render_flip(pm: &mut Pixmap, f: &FrameData<'_>) {
    let style = f.style;
    let cap = text::cap_ratio(f.face);
    let card_ratio = 0.88;
    let gap_ratio = 0.12;
    let ch = (f.h * 0.44).min(f.w * 0.80 / (2.0 * card_ratio + gap_ratio));
    let cw = ch * card_ratio;
    let card_gap = ch * gap_ratio;
    let outer_w = 2.0 * cw + card_gap;

    let fm = f.footer_metrics(ch * 0.72, outer_w, cap);
    let bar_h = (ch * 0.016).max(2.0);
    let sec_h = ch * 0.34;
    let sec_w = sec_h * 1.18;
    let gap_clock = ch * 0.16;

    let mut block_h = ch + fm.extra_h;
    match style.seconds {
        SecondsStyle::Bar => block_h += gap_clock + bar_h,
        SecondsStyle::Digits => block_h += gap_clock + sec_h,
        SecondsStyle::Off => {}
    }

    let (cx, top) = f.anchor(block_h);
    let left = cx - outer_w / 2.0;

    let h_str = if style.twelve_hour { format!("{}", f.hour) } else { format!("{:02}", f.hour) };
    let m_str = format!("{:02}", f.minute);
    let ampm = style.twelve_hour.then(|| if f.now.hour() < 12 { "AM" } else { "PM" });

    draw_flip_card(pm, (left, top), (cw, ch), &h_str, f.fg, style.background, f.face, cap, ampm);
    draw_flip_card(
        pm,
        (left + cw + card_gap, top),
        (cw, ch),
        &m_str,
        f.fg,
        style.background,
        f.face,
        cap,
        None,
    );

    let mut y = top + ch;
    match style.seconds {
        SecondsStyle::Bar => {
            y += gap_clock;
            draw_seconds_bar(pm, left, left + outer_w, y, bar_h, f.fg, f.second);
            y += bar_h;
        }
        SecondsStyle::Digits => {
            y += gap_clock;
            let s_str = format!("{:02}", f.second);
            draw_flip_card(
                pm,
                (cx - sec_w / 2.0, y),
                (sec_w, sec_h),
                &s_str,
                f.fg,
                style.background,
                f.face,
                cap,
                None,
            );
            y += sec_h;
        }
        SecondsStyle::Off => {}
    }

    f.draw_labels(pm, cx, y, cap, &fm);
}

#[allow(clippy::too_many_arguments)]
fn draw_flip_card(
    pm: &mut Pixmap,
    origin: (f32, f32),
    size: (f32, f32),
    label: &str,
    fg: [u8; 3],
    bg: [u8; 3],
    face: &Face<'static>,
    cap: f32,
    corner_badge: Option<&str>,
) {
    let (x, y) = origin;
    let (w, h) = size;
    let radius = (h * 0.085).min(w * 0.14);
    let mid_y = y + h / 2.0;

    // Upper flap sits slightly brighter than the lower flap for physical depth on OLED black.
    let top_fill = effective_color(fg, bg, 0.085);
    let bot_fill = effective_color(fg, bg, 0.052);
    if let Some(card) = rounded_rect_path(x, y, w, h, radius) {
        pm.fill_path(
            &card,
            &paint_rgba(top_fill, 255),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
        if let Some(bot_clip) = rounded_rect_path(x, mid_y, w, h / 2.0, radius) {
            pm.fill_path(
                &bot_clip,
                &paint_rgba(bot_fill, 255),
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
        // Fill square top seam of lower half so the rounded corners only appear at bottom.
        let mut seam_pb = PathBuilder::new();
        seam_pb.move_to(x, mid_y);
        seam_pb.line_to(x + w, mid_y);
        seam_pb.line_to(x + w, (mid_y + radius).min(y + h));
        seam_pb.line_to(x, (mid_y + radius).min(y + h));
        seam_pb.close();
        if let Some(seam) = seam_pb.finish() {
            pm.fill_path(
                &seam,
                &paint_rgba(bot_fill, 255),
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        }
        let border = Stroke { width: (h * 0.008).max(1.0), ..Stroke::default() };
        pm.stroke_path(&card, &paint_rgba(fg, 30), &border, Transform::identity(), None);
    }

    if let Some(badge) = corner_badge {
        let paint = paint_rgba(fg, 165);
        text::draw(
            pm,
            face,
            badge,
            (x + w * 0.17, y + h * 0.145),
            &TextStyle { size: h * 0.09, tracking: 0.16, anchor: Anchor::Center, paint: &paint },
        );
    }

    let tracking = 0.02;
    // Measure against two digits so single-digit 12-hour hours match the minute card's cap height.
    let ref_w = text::measure(face, "00", 1.0, tracking).max(0.001);
    let unit_w = text::measure(face, label, 1.0, tracking).max(ref_w);
    let font_size = (h * 0.72).min(w * 0.84 / unit_w);
    let baseline = mid_y + (font_size * cap) / 2.0;
    let digit_paint = paint_rgba(fg, 245);
    text::draw(
        pm,
        face,
        label,
        (x + w / 2.0, baseline),
        &TextStyle { size: font_size, tracking, anchor: Anchor::Center, paint: &digit_paint },
    );

    // Split-flap center hinge line cutting cleanly across the card and digits.
    let split_h = (h * 0.024).max(2.0);
    let split_stroke = Stroke { width: split_h, ..Stroke::default() };
    stroke_line(pm, (x, mid_y), (x + w, mid_y), &paint_rgba(bg, 255), &split_stroke);

    // Tiny left/right hinge pins.
    let pin_w = (w * 0.026).max(2.0);
    let pin_h = (h * 0.075).max(3.0);
    let pin_stroke = Stroke { width: pin_w, line_cap: LineCap::Round, ..Stroke::default() };
    let pin_paint = paint_rgba(fg, 36);
    stroke_line(
        pm,
        (x + pin_w, mid_y - pin_h / 2.0),
        (x + pin_w, mid_y + pin_h / 2.0),
        &pin_paint,
        &pin_stroke,
    );
    stroke_line(
        pm,
        (x + w - pin_w, mid_y - pin_h / 2.0),
        (x + w - pin_w, mid_y + pin_h / 2.0),
        &pin_paint,
        &pin_stroke,
    );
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

/// Draw a single seven-segment digit with its top-left at `origin` and height `h`.
/// `None` draws only the dim "unlit" segments (used for a blank leading hour digit).
fn draw_digit(
    pm: &mut Pixmap,
    origin: (f32, f32),
    h: f32,
    digit: Option<u8>,
    color: [u8; 3],
    ts: Transform,
    glow: bool,
) {
    let (x, y) = origin;
    let w = DIGIT_W * h;
    let t = THICKNESS * h;
    let g = t * 0.8; // shortening at each segment end so neighbours don't touch

    let (x0, x1) = (x, x + w);
    let (y0, ym, y2) = (y, y + h / 2.0, y + h);

    // a, b, c, d, e, f, g
    let lines: [((f32, f32), (f32, f32)); 7] = [
        ((x0 + g, y0), (x1 - g, y0)),
        ((x1, y0 + g), (x1, ym - g)),
        ((x1, ym + g), (x1, y2 - g)),
        ((x0 + g, y2), (x1 - g, y2)),
        ((x0, ym + g), (x0, y2 - g)),
        ((x0, y0 + g), (x0, ym - g)),
        ((x0 + g, ym), (x1 - g, ym)),
    ];

    let mask = digit.map_or(0, |d| SEGMENTS[(d % 10) as usize]);
    let ghost = paint_rgba(color, GHOST_ALPHA);
    let core = paint_rgba(color, 255);
    let stroke_w = |width: f32| Stroke { width, line_cap: LineCap::Round, ..Stroke::default() };

    let paths = lines.map(|((ax, ay), (bx, by))| {
        let mut pb = PathBuilder::new();
        pb.move_to(ax, ay);
        pb.line_to(bx, by);
        pb.finish()
    });

    // 1. dim "unlit" segments (skip lit ones so they aren't drawn twice)
    let core_stroke = stroke_w(t);
    for (bit, path) in paths.iter().enumerate() {
        if let (true, Some(path)) = (mask & (1 << bit) == 0, path) {
            pm.stroke_path(path, &ghost, &core_stroke, ts, None);
        }
    }
    // 2. glow: a few wide, faint strokes under the lit segments
    if glow {
        let glow_paint = paint_rgba(color, GLOW_ALPHA);
        for mult in GLOW_STEPS {
            let stroke = stroke_w(t * mult);
            for (bit, path) in paths.iter().enumerate() {
                if let (true, Some(path)) = (mask & (1 << bit) != 0, path) {
                    pm.stroke_path(path, &glow_paint, &stroke, ts, None);
                }
            }
        }
    }
    // 3. lit segments
    for (bit, path) in paths.iter().enumerate() {
        if let (true, Some(path)) = (mask & (1 << bit) != 0, path) {
            pm.stroke_path(path, &core, &core_stroke, ts, None);
        }
    }
}

/// Two dots, centred horizontally on `origin.0`. When `on` is false they are dimmed.
fn draw_colon(
    pm: &mut Pixmap,
    origin: (f32, f32),
    h: f32,
    color: [u8; 3],
    ts: Transform,
    glow: bool,
    on: bool,
) {
    let (cx, y) = origin;
    let r = THICKNESS * h * 0.62;
    let core = paint_rgba(color, if on { 255 } else { COLON_DIM_ALPHA });
    let glow_paint = paint_rgba(color, GLOW_ALPHA);
    for frac in [0.30_f32, 0.70] {
        let cy = y + h * frac;
        if glow && on {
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
                for seconds in [SecondsStyle::Bar, SecondsStyle::Digits, SecondsStyle::Off] {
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
}
