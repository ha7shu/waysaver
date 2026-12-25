//! Optional laptop battery reader for Linux (`/sys/class/power_supply`).
//!
//! Reads sysfs directly with zero external dependencies. Returns `None` on
//! desktops or when no system battery is present.

use std::{fs, path::Path};

const SYSFS_POWER_SUPPLY: &str = "/sys/class/power_supply";

/// Combined battery percentage and status.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BatteryInfo {
    /// Percentage in `0..=100`.
    pub percent: u8,
    /// Uppercase status label (e.g. `"CHARGING"`, `"FULL"`), omitted when discharging.
    pub status: Option<String>,
    /// True when the system is running on battery power (not charging / AC / full).
    pub discharging: bool,
}

impl BatteryInfo {
    /// Short display label such as `"82%"` or `"82% · CHARGING"`.
    pub fn label(&self) -> String {
        match &self.status {
            Some(status) => format!("{}% · {status}", self.percent),
            None => format!("{}%", self.percent),
        }
    }
}

/// Read the system battery state from `/sys/class/power_supply`.
pub fn read() -> Option<BatteryInfo> {
    read_from(Path::new(SYSFS_POWER_SUPPLY))
}

fn read_from(dir: &Path) -> Option<BatteryInfo> {
    let entries = fs::read_dir(dir).ok()?;
    let mut sum = 0u32;
    let mut count = 0u32;
    let mut status = None;
    let mut saw_ac = false;
    let mut saw_discharging = false;

    for entry in entries.flatten() {
        let path = entry.path();
        if read_trimmed(&path.join("type")).as_deref() != Some("Battery") {
            continue;
        }
        // Skip wireless mouse/keyboard/headset batteries reported as `Device`.
        if read_trimmed(&path.join("scope")).as_deref() == Some("Device") {
            continue;
        }
        let Some(cap) = read_trimmed(&path.join("capacity")).and_then(|s| s.parse::<u16>().ok())
        else {
            continue;
        };
        sum += u32::from(cap.min(100));
        count += 1;

        let raw_status = read_trimmed(&path.join("status"));
        if let Some(s) = raw_status {
            match s.as_str() {
                "Charging" => {
                    status = Some("CHARGING".to_string());
                    saw_ac = true;
                }
                "Full" => {
                    if status.is_none() {
                        status = Some("FULL".to_string());
                    }
                    saw_ac = true;
                }
                "Not charging" => {
                    if status.is_none() {
                        status = Some("AC".to_string());
                    }
                    saw_ac = true;
                }
                "Discharging" => saw_discharging = true,
                _ => {}
            }
        }
    }

    if count == 0 {
        return None;
    }
    let avg = (sum + count / 2) / count;
    Some(BatteryInfo {
        percent: avg.min(100) as u8,
        status,
        discharging: saw_discharging && !saw_ac,
    })
}

fn read_trimmed(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("waysaver-bat-{tag}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_supply(root: &Path, name: &str, kind: &str, scope: Option<&str>, cap: &str, st: &str) {
        let p = root.join(name);
        fs::create_dir_all(&p).unwrap();
        fs::write(p.join("type"), kind).unwrap();
        if let Some(sc) = scope {
            fs::write(p.join("scope"), sc).unwrap();
        }
        fs::write(p.join("capacity"), cap).unwrap();
        fs::write(p.join("status"), st).unwrap();
    }

    #[test]
    fn reads_system_battery_and_skips_peripherals() {
        let root = temp_dir("single");
        write_supply(&root, "BAT0", "Battery\n", Some("System\n"), "74\n", "Charging\n");
        write_supply(&root, "hid_mouse", "Battery", Some("Device"), "20", "Discharging");
        write_supply(&root, "AC", "Mains", None, "100", "Full");

        let info = read_from(&root).unwrap();
        assert_eq!(info.percent, 74);
        assert_eq!(info.label(), "74% · CHARGING");
        assert!(!info.discharging);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn averages_dual_batteries_and_omits_discharging_label() {
        let root = temp_dir("dual");
        write_supply(&root, "BAT0", "Battery", None, "60", "Discharging");
        write_supply(&root, "BAT1", "Battery", None, "80", "Discharging");

        let info = read_from(&root).unwrap();
        assert_eq!(info.percent, 70);
        assert_eq!(info.label(), "70%");
        assert!(info.discharging);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn returns_none_when_missing_or_empty() {
        let missing = Path::new("/tmp/waysaver-no-such-power-supply");
        assert!(read_from(missing).is_none());
    }
}
