//! The idle daemon.
//!
//! Asks the compositor (via the `ext-idle-notify-v1` protocol) to tell us when
//! the user has been idle for a while, then launches `waysaver show` as a child
//! process. When the user comes back, the child is terminated.
//!
//! Uses `calloop` to poll `config.toml` for modification time changes so
//! `timeout` updates reload live without restarting the daemon (style changes
//! take effect automatically the next time `waysaver show` opens).

use std::{
    fs, io,
    path::{Path, PathBuf},
    process::{Child, Command},
    time::{Duration, SystemTime},
};

use anyhow::{Context, Result};
use calloop::{
    EventLoop,
    timer::{TimeoutAction, Timer},
};
use calloop_wayland_source::WaylandSource;
use wayland_client::{
    Connection, Dispatch, QueueHandle, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_registry, wl_seat},
};
use wayland_protocols::ext::idle_notify::v1::client::{
    ext_idle_notification_v1::{self, ExtIdleNotificationV1},
    ext_idle_notifier_v1::ExtIdleNotifierV1,
};

use crate::config;

const CONFIG_POLL_INTERVAL: Duration = Duration::from_secs(2);

/// Run the daemon forever.
///
/// * `cli_timeout`     – explicit `--timeout` from CLI (locks timeout when set).
/// * `initial_timeout` – resolved starting timeout in seconds.
/// * `show_args`       – extra arguments forwarded to `waysaver show`.
pub fn run(cli_timeout: Option<u64>, initial_timeout: u64, show_args: Vec<String>) -> Result<()> {
    let conn = Connection::connect_to_env()
        .context("could not connect to a Wayland compositor (is WAYLAND_DISPLAY set?)")?;
    let (globals, queue) = registry_queue_init::<Daemon>(&conn)?;
    let qh = queue.handle();

    let notifier: ExtIdleNotifierV1 = globals.bind(&qh, 1..=1, ()).context(
        "compositor does not support ext-idle-notify-v1 (KDE Plasma 6 / KWin, Sway, Hyprland do)",
    )?;
    let seat: wl_seat::WlSeat = globals.bind(&qh, 1..=1, ()).context("no wl_seat available")?;

    let ms = u32::try_from(Duration::from_secs(initial_timeout).as_millis())
        .context("timeout too large")?;
    let notification = notifier.get_idle_notification(ms, &seat, &qh, ());
    let config_path = config::default_path();
    let config_mtime = config_path.as_deref().and_then(file_mtime);

    let mut event_loop: EventLoop<Daemon> = EventLoop::try_new()?;
    WaylandSource::new(conn, queue)
        .insert(event_loop.handle())
        .map_err(|e| anyhow::anyhow!("failed to register wayland source: {e}"))?;

    let mut daemon = Daemon {
        child: None,
        exe: std::env::current_exe().context("cannot locate own executable")?,
        show_args,
        notifier,
        seat,
        qh,
        notification: Some(notification),
        cli_timeout,
        timeout_secs: initial_timeout,
        config_path,
        config_mtime,
    };

    if cli_timeout.is_none() {
        event_loop
            .handle()
            .insert_source(Timer::from_duration(CONFIG_POLL_INTERVAL), |_, _, daemon| {
                daemon.reload_config_if_changed();
                TimeoutAction::ToDuration(CONFIG_POLL_INTERVAL)
            })
            .map_err(|e| anyhow::anyhow!("failed to register config reload timer: {e}"))?;
    }

    eprintln!(
        "waysaver: idle daemon running, saver starts after {}s of inactivity",
        initial_timeout
    );
    loop {
        event_loop.dispatch(None, &mut daemon)?;
    }
}

fn file_mtime(path: &Path) -> Option<SystemTime> {
    fs::metadata(path).ok().and_then(|m| m.modified().ok())
}

struct Daemon {
    child: Option<Child>,
    exe: PathBuf,
    show_args: Vec<String>,
    notifier: ExtIdleNotifierV1,
    seat: wl_seat::WlSeat,
    qh: QueueHandle<Self>,
    notification: Option<ExtIdleNotificationV1>,
    cli_timeout: Option<u64>,
    timeout_secs: u64,
    config_path: Option<PathBuf>,
    config_mtime: Option<SystemTime>,
}

impl Daemon {
    fn reload_config_if_changed(&mut self) {
        if self.cli_timeout.is_some() {
            return;
        }
        let Some(path) = self.config_path.as_deref() else { return };
        let mtime = file_mtime(path);
        if mtime == self.config_mtime {
            return;
        }
        self.config_mtime = mtime;

        let cfg = match config::load_from(path) {
            Ok(cfg) => cfg,
            Err(e) => {
                eprintln!("waysaver: ignoring invalid config update: {e:#}");
                return;
            }
        };
        let new_timeout = cfg.timeout.unwrap_or(300);
        if new_timeout == self.timeout_secs {
            return;
        }
        let Ok(ms) = u32::try_from(Duration::from_secs(new_timeout).as_millis()) else {
            eprintln!("waysaver: ignoring out-of-range timeout {new_timeout}s");
            return;
        };
        if let Some(old) = self.notification.take() {
            old.destroy();
        }
        self.notification = Some(self.notifier.get_idle_notification(ms, &self.seat, &self.qh, ()));
        self.timeout_secs = new_timeout;
        eprintln!("waysaver: reloaded config (timeout = {}s)", new_timeout);
    }

    fn start_saver(&mut self) {
        if let Some(child) = &mut self.child {
            if matches!(child.try_wait(), Ok(None)) {
                return;
            }
            self.child = None;
        }
        match spawn_saver(&self.exe, &self.show_args) {
            Ok(child) => self.child = Some(child),
            Err(e) => eprintln!("waysaver: failed to start saver: {e}"),
        }
    }

    fn stop_saver(&mut self) {
        if let Some(mut child) = self.child.take() {
            if matches!(child.try_wait(), Ok(None)) {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
}

fn spawn_saver(exe: &Path, show_args: &[String]) -> io::Result<Child> {
    match Command::new(exe).arg("show").args(show_args).spawn() {
        Ok(child) => Ok(child),
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            for fallback in fallback_exe_candidates(exe) {
                if let Ok(child) = Command::new(&fallback).arg("show").args(show_args).spawn() {
                    return Ok(child);
                }
            }
            Err(err)
        }
        Err(err) => Err(err),
    }
}

/// If the daemon's original executable path was replaced or moved while running,
/// try the path without Linux's `" (deleted)"` suffix, then `waysaver` on `PATH`.
fn fallback_exe_candidates(exe: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(s) = exe.to_str() {
        if let Some(stripped) = s.strip_suffix(" (deleted)") {
            out.push(PathBuf::from(stripped));
        }
    }
    out.push(PathBuf::from("waysaver"));
    out
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.stop_saver();
        if let Some(n) = self.notification.take() {
            n.destroy();
        }
    }
}

impl Dispatch<ExtIdleNotificationV1, ()> for Daemon {
    fn event(
        state: &mut Self,
        _: &ExtIdleNotificationV1,
        event: ext_idle_notification_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_idle_notification_v1::Event::Idled => state.start_saver(),
            ext_idle_notification_v1::Event::Resumed => state.stop_saver(),
            _ => {}
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Daemon {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_noop!(Daemon: ignore wl_seat::WlSeat);
delegate_noop!(Daemon: ignore ExtIdleNotifierV1);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_candidates_strip_deleted_suffix() {
        let p = Path::new("/usr/local/bin/waysaver (deleted)");
        assert_eq!(
            fallback_exe_candidates(p),
            vec![PathBuf::from("/usr/local/bin/waysaver"), PathBuf::from("waysaver")]
        );
        let normal = Path::new("/usr/local/bin/waysaver");
        assert_eq!(fallback_exe_candidates(normal), vec![PathBuf::from("waysaver")]);
    }
}
