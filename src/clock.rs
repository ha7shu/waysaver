//! Clock rendering.
//!
//! Everything here is pure drawing into a [`tiny_skia::Pixmap`]: it knows nothing
//! about Wayland, which keeps it easy to test (see the `preview` subcommand) and
//! easy to swap for a different "face" later.
//!
//! The current face is a seven-segment display drawn from vector shapes, with a
//! soft glow, a slight slant, a pulsing colon, a seconds progress bar and a
//! tracked-out date line set in an embedded font (see [`crate::text`]).

use std::fmt::Write as _;

use chrono::{
    DateTime, Local, NaiveDateTime, Timelike,
    format::{Item, StrftimeItems},
};
use tiny_skia::{Color, FillRule, LineCap, Paint, PathBuilder, Pixmap, Stroke, Transform};

use crate::text::{self, Anchor, TextStyle};

/// Default `strftime` pattern for the date line (rendered in upper case).
pub const DEFAULT_DATE_FORMAT: &str = "%A · %-d %B %Y";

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

/// User-facing look & feel options.
#[derive(Clone, Debug)]
pub struct ClockStyle {
    /// Colour of lit segments and text, as RGB.
    pub color: [u8; 3],
    /// Background colour (pure black is best for OLED panels).
    pub background: [u8; 3],
    pub seconds: SecondsStyle,
    /// 12-hour clock (with an AM/PM label) instead of 24-hour.
    pub twelve_hour: bool,
    /// Slowly move the clock around to reduce burn-in on OLED panels.
    pub drift: bool,
    /// Soft glow around lit segments.
    pub glow: bool,
    /// Italic-style slant on the digits.
    pub slant: bool,
    /// Dim the colon on odd seconds.
    pub pulse_colon: bool,
    /// `strftime` pattern for the date line; `None` hides it.
    pub date_format: Option<String>,
}

impl Default for ClockStyle {
    fn default() -> Self {
        Self {
            color: [0xff, 0xb0, 0x00], // amber
            background: [0, 0, 0],
            seconds: SecondsStyle::Bar,
            twelve_hour: false,
            drift: true,
            glow: true,
            slant: true,
            pulse_colon: true,
            date_format: Some(DEFAULT_DATE_FORMAT.to_string()),
        }
    }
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

/// Draw one frame of the clock onto `pm`, which is cleared to the background first.
pub fn render(pm: &mut Pixmap, now: DateTime<Local>, style: &ClockStyle) {
    let bg = style.background;
    pm.fill(Color::from_rgba8(bg[0], bg[1], bg[2], 255));

    let (w, h) = (pm.width() as f32, pm.height() as f32);
    if w < 8.0 || h < 8.0 {
        return;
    }

    let face = text::font();
    let skew = if style.slant { SLANT } else { 0.0 };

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

    // --- Sizes ------------------------------------------------------------
    // Digit height: limited by both screen width and screen height.
    let dh = (h * 0.34).min(w * 0.78 / (GRID_UNITS + THICKNESS + skew));
    let t = THICKNESS * dh;
    let grid_w = GRID_UNITS * dh; // centre-line span of the digit row
    let outer_w = grid_w + t; // visual width of the digit row

    // Date line: as large as is pleasant, shrunk to never be wider than the clock.
    let date = style
        .date_format
        .as_deref()
        .map(|fmt| format_date(&now, fmt))
        .filter(|s| !s.trim().is_empty());
    let tracking = 0.30;
    let cap = text::cap_ratio(&face);
    let date_size = date.as_deref().map_or(0.0, |d| {
        let unit = text::measure(&face, d, 1.0, tracking).max(0.001);
        (dh * 0.125).min(outer_w / unit)
    });

    let bar_h = (dh * 0.018).max(2.0);
    let sec_h = dh * 0.26;
    let gap_clock = dh * 0.24;
    let gap_date = dh * 0.30;

    let mut block_h = dh;
    match style.seconds {
        SecondsStyle::Bar => block_h += gap_clock + bar_h,
        SecondsStyle::Digits => block_h += gap_clock + sec_h + t,
        SecondsStyle::Off => {}
    }
    if date.is_some() {
        block_h += gap_date + date_size * cap;
    }

    // --- Position (with optional burn-in drift) ------------------------------
    let mut cx = w / 2.0;
    let mut top = (h - block_h) / 2.0;
    if style.drift {
        // Deterministic wander that changes once a minute.
        let m = (now.hour() * 60 + minute) as f32;
        cx += (m * 0.91).sin() * w * 0.04;
        top += (m * 0.57).cos() * h * 0.04;
    }
    let left = cx - grid_w / 2.0; // x of the first segment centre-line

    // --- Main row: H H : M M ----------------------------------------------------
    let yc = top + dh / 2.0;
    let ts = skew_transform(skew, yc);
    let lead = if style.twelve_hour && hour < 10 { None } else { Some((hour / 10) as u8) };
    let digits =
        [lead, Some((hour % 10) as u8), Some((minute / 10) as u8), Some((minute % 10) as u8)];

    let mut x = left;
    for (i, d) in digits.iter().enumerate() {
        draw_digit(pm, (x, top), dh, *d, style, ts, style.glow);
        x += (DIGIT_W + GAP) * dh;
        if i == 1 {
            let on = !style.pulse_colon || second % 2 == 0;
            draw_colon(pm, x + COLON_W * dh / 2.0, top, dh, style, ts, on);
            x += (COLON_W + GAP) * dh;
        }
    }

    if style.twelve_hour {
        let label = if now.hour() < 12 { "AM" } else { "PM" };
        let paint = paint_rgba(style.color, 150);
        text::draw(
            pm,
            &face,
            label,
            (left + grid_w + t / 2.0, top - dh * 0.10),
            &TextStyle { size: dh * 0.11, tracking: 0.2, anchor: Anchor::Right, paint: &paint },
        );
    }

    // --- Seconds ---------------------------------------------------------------
    let mut y = top + dh;
    match style.seconds {
        SecondsStyle::Bar => {
            y += gap_clock + bar_h / 2.0;
            let r = bar_h / 2.0;
            let (x0, x1) = (left - t / 2.0 + r, left + grid_w + t / 2.0 - r);
            let stroke = Stroke { width: bar_h, line_cap: LineCap::Round, ..Stroke::default() };
            stroke_line(pm, (x0, y), (x1, y), &paint_rgba(style.color, BAR_TRACK_ALPHA), &stroke);
            if second > 0 {
                let fill_to = x0 + (x1 - x0) * second as f32 / 60.0;
                stroke_line(pm, (x0, y), (fill_to, y), &paint_rgba(style.color, 215), &stroke);
            }
            y += bar_h / 2.0;
        }
        SecondsStyle::Digits => {
            y += gap_clock;
            let sw = (2.0 * DIGIT_W + GAP) * sec_h;
            let sx = cx - sw / 2.0;
            let ts = skew_transform(skew, y + sec_h / 2.0);
            draw_digit(pm, (sx, y), sec_h, Some((second / 10) as u8), style, ts, false);
            let nx = sx + (DIGIT_W + GAP) * sec_h;
            draw_digit(pm, (nx, y), sec_h, Some((second % 10) as u8), style, ts, false);
            y += sec_h + t;
        }
        SecondsStyle::Off => {}
    }

    // --- Date line ---------------------------------------------------------------
    if let Some(date) = date {
        let baseline = y + gap_date + date_size * cap;
        let paint = paint_rgba(style.color, 165);
        text::draw(
            pm,
            &face,
            &date,
            (cx, baseline),
            &TextStyle { size: date_size, tracking, anchor: Anchor::Center, paint: &paint },
        );
    }
}

fn format_date(now: &DateTime<Local>, fmt: &str) -> String {
    let mut s = String::new();
    // `validate_date_format` guards the CLI, but never panic while drawing.
    if write!(s, "{}", now.format(fmt)).is_err() {
        s = fmt.to_string();
    }
    s.to_uppercase()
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
    style: &ClockStyle,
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
    let ghost = paint_rgba(style.color, GHOST_ALPHA);
    let core = paint_rgba(style.color, 255);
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
        let glow_paint = paint_rgba(style.color, GLOW_ALPHA);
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

/// Two dots, centred horizontally on `cx`. When `on` is false they are dimmed.
fn draw_colon(
    pm: &mut Pixmap,
    cx: f32,
    y: f32,
    h: f32,
    style: &ClockStyle,
    ts: Transform,
    on: bool,
) {
    let r = THICKNESS * h * 0.62;
    let core = paint_rgba(style.color, if on { 255 } else { COLON_DIM_ALPHA });
    let glow_paint = paint_rgba(style.color, GLOW_ALPHA);
    for frac in [0.30_f32, 0.70] {
        let cy = y + h * frac;
        if style.glow && on {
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
    fn renders_every_option_combination_on_odd_sizes() {
        for (w, h) in [(1, 1), (10, 10), (300, 2000), (1280, 720)] {
            for seconds in [SecondsStyle::Bar, SecondsStyle::Digits, SecondsStyle::Off] {
                for twelve_hour in [false, true] {
                    for date in [None, Some(DEFAULT_DATE_FORMAT.to_string())] {
                        let style = ClockStyle {
                            seconds,
                            twelve_hour,
                            date_format: date,
                            ..ClockStyle::default()
                        };
                        let mut pm = Pixmap::new(w, h).unwrap();
                        render(&mut pm, Local::now(), &style);
                    }
                }
            }
        }
    }
}
