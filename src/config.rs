//! Optional flat TOML configuration file (`~/.config/waysaver/config.toml`).
//!
//! Uses a tiny, dependency-free parser for `key = value` pairs so the binary
//! stays small and builds without pulling in `serde` / `toml`.

use std::{
    env, fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};

use crate::clock::{self, ClockFace, NightHours, SecondsStyle};

/// User configuration loaded from `config.toml`. Every field is optional so
/// built-in defaults apply when omitted and CLI flags always override values.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    pub timeout: Option<u64>,
    pub face: Option<ClockFace>,
    pub color: Option<[u8; 3]>,
    pub background: Option<[u8; 3]>,
    pub brightness: Option<f32>,
    pub night_dim: Option<f32>,
    pub night_hours: Option<NightHours>,
    pub seconds: Option<SecondsStyle>,
    pub twelve_hour: Option<bool>,
    pub date: Option<bool>,
    pub date_format: Option<String>,
    pub battery: Option<bool>,
    pub drift: Option<bool>,
    pub glow: Option<bool>,
    pub slant: Option<bool>,
    pub pulse_colon: Option<bool>,
    pub fade: Option<bool>,
}

/// Resolve `$XDG_CONFIG_HOME/waysaver/config.toml`, falling back to
/// `$HOME/.config/waysaver/config.toml`.
pub fn default_path() -> Option<PathBuf> {
    if let Some(dir) = env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir).join("waysaver/config.toml"));
    }
    env::var_os("HOME")
        .filter(|v| !v.is_empty())
        .map(|home| PathBuf::from(home).join(".config/waysaver/config.toml"))
}

/// Load the default configuration file. A missing file returns [`Config::default`].
pub fn load_default() -> Result<Config> {
    match default_path() {
        Some(path) => load_from(&path),
        None => Ok(Config::default()),
    }
}

/// Load configuration from `path`. A missing file returns [`Config::default`].
pub fn load_from(path: &Path) -> Result<Config> {
    let content = match fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Config::default()),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    parse(&content).with_context(|| format!("parsing {}", path.display()))
}

fn parse(input: &str) -> Result<Config> {
    let mut cfg = Config::default();

    for (idx, raw_line) in input.lines().enumerate() {
        let line_no = idx + 1;
        let line = strip_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            bail!("line {line_no}: TOML tables/sections are not supported");
        }
        let Some((key, val)) = line.split_once('=') else {
            bail!("line {line_no}: expected 'key = value', got '{line}'");
        };
        let key = key.trim();
        let val = val.trim();
        if key.is_empty() || val.is_empty() {
            bail!("line {line_no}: expected 'key = value'");
        }

        let err = |msg: String| anyhow::anyhow!("line {line_no} ({key}): {msg}");
        match key {
            "timeout" => cfg.timeout = Some(parse_u64(val).map_err(err)?),
            "face" => {
                let s = parse_string(val).map_err(err)?;
                cfg.face = Some(parse_face(&s).map_err(err)?);
            }
            "color" => {
                let s = parse_string(val).map_err(err)?;
                cfg.color = Some(clock::parse_color(&s).map_err(err)?);
            }
            "background" => {
                let s = parse_string(val).map_err(err)?;
                cfg.background = Some(clock::parse_color(&s).map_err(err)?);
            }
            "brightness" => cfg.brightness = Some(clock::parse_brightness(val).map_err(err)?),
            "night_dim" => cfg.night_dim = Some(clock::parse_brightness(val).map_err(err)?),
            "night_hours" => {
                let s = parse_string(val).map_err(err)?;
                cfg.night_hours = Some(clock::parse_night_hours(&s).map_err(err)?);
            }
            "seconds" => {
                let s = parse_string(val).map_err(err)?;
                cfg.seconds = Some(parse_seconds(&s).map_err(err)?);
            }
            "twelve_hour" => cfg.twelve_hour = Some(parse_bool(val).map_err(err)?),
            "date" => cfg.date = Some(parse_bool(val).map_err(err)?),
            "date_format" => {
                let s = parse_string(val).map_err(err)?;
                cfg.date_format = Some(clock::validate_date_format(&s).map_err(err)?);
            }
            "battery" => cfg.battery = Some(parse_bool(val).map_err(err)?),
            "drift" => cfg.drift = Some(parse_bool(val).map_err(err)?),
            "glow" => cfg.glow = Some(parse_bool(val).map_err(err)?),
            "slant" => cfg.slant = Some(parse_bool(val).map_err(err)?),
            "pulse_colon" => cfg.pulse_colon = Some(parse_bool(val).map_err(err)?),
            "fade" => cfg.fade = Some(parse_bool(val).map_err(err)?),
            _ => bail!(
                "line {line_no}: unknown key '{key}' (valid keys: timeout, face, color, \
                 background, brightness, night_dim, night_hours, seconds, twelve_hour, date, \
                 date_format, battery, drift, glow, slant, pulse_colon, fade)"
            ),
        }
    }

    Ok(cfg)
}

/// Remove a `# ...` comment when it occurs outside single or double quotes.
fn strip_comment(line: &str) -> &str {
    let mut quote: Option<char> = None;
    let mut escaped = false;

    for (i, ch) in line.char_indices() {
        match quote {
            Some('"') if escaped => escaped = false,
            Some('"') if ch == '\\' => escaped = true,
            Some(q) if ch == q => quote = None,
            Some(_) => {}
            None if ch == '"' || ch == '\'' => quote = Some(ch),
            None if ch == '#' => return &line[..i],
            None => {}
        }
    }
    line
}

fn parse_bool(val: &str) -> Result<bool, String> {
    match val {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(format!("expected true or false, got '{val}'")),
    }
}

fn parse_u64(val: &str) -> Result<u64, String> {
    let cleaned = val.replace('_', "");
    if cleaned.is_empty() || !cleaned.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("expected a non-negative integer, got '{val}'"));
    }
    cleaned.parse::<u64>().map_err(|e| e.to_string())
}

fn parse_face(val: &str) -> Result<ClockFace, String> {
    match val.trim().to_ascii_lowercase().as_str() {
        "seven-seg" | "seven_seg" => Ok(ClockFace::SevenSeg),
        "minimal" => Ok(ClockFace::Minimal),
        _ => Err(format!("expected 'seven-seg' or 'minimal', got '{val}'")),
    }
}

fn parse_seconds(val: &str) -> Result<SecondsStyle, String> {
    match val.trim().to_ascii_lowercase().as_str() {
        "bar" => Ok(SecondsStyle::Bar),
        "digits" => Ok(SecondsStyle::Digits),
        "off" => Ok(SecondsStyle::Off),
        _ => Err(format!("expected 'bar', 'digits', or 'off', got '{val}'")),
    }
}

fn parse_string(val: &str) -> Result<String, String> {
    if let Some(rest) = val.strip_prefix('\'') {
        let Some(end) = rest.find('\'') else {
            return Err("unclosed single-quoted string".to_string());
        };
        if !rest[end + 1..].is_empty() {
            return Err(format!("unexpected trailing text after string: '{}'", &rest[end + 1..]));
        }
        return Ok(rest[..end].to_string());
    }

    let Some(rest) = val.strip_prefix('"') else {
        return Err(format!("expected a quoted string, got '{val}'"));
    };
    let mut out = String::new();
    let mut chars = rest.chars();
    let mut closed = false;
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => match chars.next() {
                Some('"') => out.push('"'),
                Some('\\') => out.push('\\'),
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(other) => return Err(format!("unsupported escape '\\{other}'")),
                None => return Err("unterminated escape sequence".to_string()),
            },
            '"' => {
                closed = true;
                break;
            }
            _ => out.push(ch),
        }
    }
    if !closed {
        return Err("unclosed double-quoted string".to_string());
    }
    let trailing: String = chars.collect();
    if !trailing.is_empty() {
        return Err(format!("unexpected trailing text after string: '{trailing}'"));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_full_config() {
        let input = r##"
            # waysaver configuration
            timeout = 1_200
            face = "minimal"
            color = "ice" # inline comment
            background = "#050505"
            brightness = 0.8
            night_dim = 0.35
            night_hours = "22:00-07:00"
            seconds = 'digits'
            twelve_hour = true
            date = true
            date_format = "%A · %-d %B %Y"
            battery = true
            drift = false
            glow = true
            slant = false
            pulse_colon = false
            fade = false
        "##;
        let cfg = parse(input).unwrap();
        assert_eq!(cfg.timeout, Some(1200));
        assert_eq!(cfg.face, Some(ClockFace::Minimal));
        assert_eq!(cfg.color, Some([0x7d, 0xd3, 0xfc]));
        assert_eq!(cfg.background, Some([0x05, 0x05, 0x05]));
        assert_eq!(cfg.brightness, Some(0.8));
        assert_eq!(cfg.night_dim, Some(0.35));
        assert_eq!(cfg.night_hours, Some(NightHours::default()));
        assert_eq!(cfg.seconds, Some(SecondsStyle::Digits));
        assert_eq!(cfg.twelve_hour, Some(true));
        assert_eq!(cfg.date, Some(true));
        assert_eq!(cfg.date_format.as_deref(), Some("%A · %-d %B %Y"));
        assert_eq!(cfg.battery, Some(true));
        assert_eq!(cfg.drift, Some(false));
        assert_eq!(cfg.glow, Some(true));
        assert_eq!(cfg.slant, Some(false));
        assert_eq!(cfg.pulse_colon, Some(false));
        assert_eq!(cfg.fade, Some(false));
    }

    #[test]
    fn example_config_parses_cleanly() {
        let example = include_str!("../packaging/config.example.toml");
        let cfg = parse(example).unwrap();
        assert_eq!(cfg.timeout, Some(300));
        assert_eq!(cfg.color, Some([0xff, 0xb0, 0x00]));
        assert_eq!(cfg.background, Some([0, 0, 0]));
        assert_eq!(cfg.seconds, Some(SecondsStyle::Bar));
    }

    #[test]
    fn handles_empty_and_comments_only() {
        assert_eq!(parse("\n# just a comment\n   \n").unwrap(), Config::default());
    }

    #[test]
    fn rejects_invalid_entries() {
        assert!(parse("[section]").is_err());
        assert!(parse("color = ice").is_err());
        assert!(parse("color = \"#fff\"").is_err());
        assert!(parse("color = \"amber\" extra").is_err());
        assert!(parse("color = \"amber").is_err());
        assert!(parse("seconds = \"analog\"").is_err());
        assert!(parse("timeout = -5").is_err());
        assert!(parse("drift = yes").is_err());
        assert!(parse("date_format = \"%Q\"").is_err());
        assert!(parse("unknown = true").is_err());
        assert!(parse("not a pair").is_err());
    }

    #[test]
    fn missing_file_returns_defaults() {
        let missing = Path::new("/tmp/waysaver-does-not-exist-config.toml");
        assert_eq!(load_from(missing).unwrap(), Config::default());
    }
}
