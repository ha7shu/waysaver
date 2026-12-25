//! External idle-inhibitor detection for `waysaver daemon`.
//!
//! Native Wayland apps inhibit `ext-idle-notify-v1` directly via
//! `zwp_idle_inhibitor_v1`, but XWayland players (such as VLC 3.x), some
//! browsers, games, and video calls often do not. This module checks:
//!   * `org.freedesktop.PowerManagement.Inhibit` (`HasInhibit`)
//!   * `org.freedesktop.login1` (`block` inhibitors covering `idle`)
//!   * MPRIS2 media players reporting `PlaybackStatus = "Playing"` (optional)
//!   * Active, uncorked, unmuted audio playback/capture streams via `pactl` (optional)
//!
//! Zero external crates and zero `unsafe`: queries `busctl` (with `--timeout=2`)
//! and `pactl` only when `ext-idle-notify-v1` reports idle (never during active
//! desktop use), and fails open cleanly if a helper tool or D-Bus service is
//! unavailable.

use std::process::{Command, Stdio};

/// Which optional heuristics should block the screensaver from launching.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InhibitOptions {
    /// Block while any MPRIS2 player (`org.mpris.MediaPlayer2.*`) is playing.
    pub media: bool,
    /// Block while any non-event audio output stream is uncorked and unmuted.
    pub audio: bool,
}

impl Default for InhibitOptions {
    fn default() -> Self {
        Self { media: true, audio: true }
    }
}

/// Return a short human-readable reason if something should keep `waysaver`
/// from starting right now, or `None` when it is safe to show the screensaver.
pub fn active_reason(opts: InhibitOptions) -> Option<String> {
    if let Some(reason) = check_power_management() {
        return Some(reason);
    }
    if let Some(reason) = check_logind() {
        return Some(reason);
    }
    if opts.media {
        if let Some(reason) = check_mpris() {
            return Some(reason);
        }
    }
    if opts.audio {
        if let Some(reason) = check_audio() {
            return Some(reason);
        }
        if let Some(reason) = check_capture() {
            return Some(reason);
        }
    }
    None
}

fn run_stdout(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn check_power_management() -> Option<String> {
    let out = run_stdout(
        "busctl",
        &[
            "--user",
            "--timeout=2",
            "call",
            "org.freedesktop.PowerManagement.Inhibit",
            "/org/freedesktop/PowerManagement/Inhibit",
            "org.freedesktop.PowerManagement.Inhibit",
            "HasInhibit",
        ],
    )?;
    (out.trim() == "b true").then(|| "power-management inhibitor".to_string())
}

fn check_logind() -> Option<String> {
    let out = run_stdout(
        "busctl",
        &[
            "--system",
            "--timeout=2",
            "call",
            "org.freedesktop.login1",
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
            "ListInhibitors",
        ],
    )?;
    parse_logind_inhibitors(&out)
}

fn check_mpris() -> Option<String> {
    let list = run_stdout("busctl", &["--user", "list", "--acquired", "--no-legend"])?;
    for name in parse_mpris_names(&list) {
        let out = run_stdout(
            "busctl",
            &[
                "--user",
                "--timeout=2",
                "call",
                name,
                "/org/mpris/MediaPlayer2",
                "org.freedesktop.DBus.Properties",
                "Get",
                "ss",
                "org.mpris.MediaPlayer2.Player",
                "PlaybackStatus",
            ],
        );
        if out.as_deref().is_some_and(parse_mpris_playing) {
            let short = name.strip_prefix("org.mpris.MediaPlayer2.").unwrap_or(name);
            return Some(format!("media player ({short})"));
        }
    }
    None
}

fn check_audio() -> Option<String> {
    let out = run_stdout("pactl", &["list", "sink-inputs"])?;
    parse_active_pulse_stream(&out, "Sink Input #", "active audio")
}

fn check_capture() -> Option<String> {
    let out = run_stdout("pactl", &["list", "source-outputs"])?;
    parse_active_pulse_stream(&out, "Source Output #", "active capture")
}

/// Extract `org.mpris.MediaPlayer2.*` bus names from `busctl --user list --acquired --no-legend`.
fn parse_mpris_names(output: &str) -> Vec<&str> {
    output
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .filter(|name| name.starts_with("org.mpris.MediaPlayer2."))
        .collect()
}

/// Match `busctl` reply `v s "Playing"`.
fn parse_mpris_playing(output: &str) -> bool {
    output.trim() == "v s \"Playing\""
}

/// Parse `busctl` output for `org.freedesktop.login1.Manager.ListInhibitors` (`a(ssssuu)`).
/// Returns the first `block` inhibitor whose `what` list includes `idle`.
fn parse_logind_inhibitors(output: &str) -> Option<String> {
    let strings = scan_quoted_strings(output);
    for entry in strings.chunks_exact(4) {
        let (what, who, _why, mode) = (&entry[0], &entry[1], &entry[2], &entry[3]);
        if mode == "block" && what.split(':').any(|item| item == "idle") {
            return Some(format!("logind inhibitor ({who})"));
        }
    }
    None
}

/// Scan double-quoted strings from `busctl` plain output, honoring `\"` and `\\`.
fn scan_quoted_strings(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut chars = input.chars();
    while let Some(ch) = chars.next() {
        if ch != '"' {
            continue;
        }
        let mut s = String::new();
        while let Some(c) = chars.next() {
            match c {
                '\\' => {
                    if let Some(esc) = chars.next() {
                        s.push(esc);
                    }
                }
                '"' => break,
                other => s.push(other),
            }
        }
        out.push(s);
    }
    out
}

/// Inspect `pactl list sink-inputs` or `source-outputs` and return a reason
/// when a non-event, non-meter stream is uncorked and unmuted.
fn parse_active_pulse_stream(output: &str, block_prefix: &str, label: &str) -> Option<String> {
    let mut corked = false;
    let mut muted = false;
    let mut role: Option<String> = None;
    let mut media_name: Option<String> = None;
    let mut app_name: Option<String> = None;
    let mut in_block = false;

    let check = |corked: bool,
                 muted: bool,
                 role: &Option<String>,
                 media_name: &Option<String>,
                 app_name: &Option<String>| {
        let is_event = role.as_deref().is_some_and(|r| {
            r.eq_ignore_ascii_case("event") || r.eq_ignore_ascii_case("notification")
        });
        let is_meter = media_name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case("peak detect"));
        if corked || muted || is_event || is_meter {
            None
        } else {
            Some(format!("{label} ({})", app_name.as_deref().unwrap_or("stream")))
        }
    };

    for raw in output.lines() {
        let line = raw.trim();
        if line.starts_with(block_prefix) {
            if in_block {
                if let Some(reason) = check(corked, muted, &role, &media_name, &app_name) {
                    return Some(reason);
                }
            }
            in_block = true;
            corked = false;
            muted = false;
            role = None;
            media_name = None;
            app_name = None;
            continue;
        }
        if !in_block {
            continue;
        }
        if let Some(val) = line.strip_prefix("Corked:") {
            corked = val.trim().eq_ignore_ascii_case("yes");
        } else if let Some(val) = line.strip_prefix("Mute:") {
            muted = val.trim().eq_ignore_ascii_case("yes");
        } else if let Some(val) = line.strip_prefix("media.role = ") {
            role = scan_quoted_strings(val).into_iter().next();
        } else if let Some(val) = line.strip_prefix("media.name = ") {
            media_name = scan_quoted_strings(val).into_iter().next();
        } else if let Some(val) = line.strip_prefix("application.name = ") {
            app_name = scan_quoted_strings(val).into_iter().next();
        }
    }

    if in_block { check(corked, muted, &role, &media_name, &app_name) } else { None }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mpris_names_and_playing_state() {
        let list = "\
org.freedesktop.PowerManagement :1.23 org_kde_powerde ford - -
org.mpris.MediaPlayer2.vlc :1.1082 vlc ford - -
org.mpris.MediaPlayer2.firefox.instance_1_2 :1.55 firefox ford - -
";
        assert_eq!(
            parse_mpris_names(list),
            vec!["org.mpris.MediaPlayer2.vlc", "org.mpris.MediaPlayer2.firefox.instance_1_2"]
        );
        assert!(parse_mpris_playing("v s \"Playing\"\n"));
        assert!(!parse_mpris_playing("v s \"Paused\"\n"));
        assert!(!parse_mpris_playing("v s \"Stopped\"\n"));
    }

    #[test]
    fn parses_logind_idle_block_inhibitors() {
        let no_idle = r#"a(ssssuu) 2 "sleep" "ModemManager" "reset" "delay" 0 650 "handle-lid-switch" "PowerDevil" "handles \"power\"" "block" 1000 1390"#;
        assert_eq!(parse_logind_inhibitors(no_idle), None);

        let with_idle = r#"a(ssssuu) 2 "sleep" "NetworkManager" "off" "delay" 0 592 "idle:sleep" "Steam" "Playing game" "block" 1000 4242"#;
        assert_eq!(
            parse_logind_inhibitors(with_idle),
            Some("logind inhibitor (Steam)".to_string())
        );
    }

    #[test]
    fn parses_pactl_sink_inputs_and_skips_corked_muted_and_events() {
        let sample = r#"
Sink Input #1
	Corked: yes
	Mute: no
	Properties:
		application.name = "Paused Player"

Sink Input #2
	Corked: no
	Mute: yes
	Properties:
		application.name = "Muted Call"

Sink Input #3
	Corked: no
	Mute: no
	Properties:
		media.role = "event"
		application.name = "System Sounds"

Sink Input #4
	Corked: no
	Mute: no
	Properties:
		application.name = "VLC media player (LibVLC 3.0.24)"
		media.role = "video"
"#;
        assert_eq!(
            parse_active_pulse_stream(sample, "Sink Input #", "active audio"),
            Some("active audio (VLC media player (LibVLC 3.0.24))".to_string())
        );

        let none_active = r#"
Sink Input #1
	Corked: yes
	Mute: no
	Properties:
		application.name = "Paused"
"#;
        assert_eq!(parse_active_pulse_stream(none_active, "Sink Input #", "active audio"), None);

        let sources = r#"
Source Output #10
	Corked: no
	Mute: no
	Properties:
		media.name = "Peak detect"
		application.name = "PulseAudio Volume Control"

Source Output #11
	Corked: no
	Mute: no
	Properties:
		media.name = "OBS Studio"
		application.name = "OBS"
"#;
        assert_eq!(
            parse_active_pulse_stream(sources, "Source Output #", "active capture"),
            Some("active capture (OBS)".to_string())
        );
    }
}
