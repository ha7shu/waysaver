//! The idle daemon.
//!
//! Asks the compositor (via the `ext-idle-notify-v1` protocol) to tell us when
//! the user has been idle for a while, then launches `waysaver show` as a child
//! process. When the user comes back, the child is terminated.
//!
//! We use `get_idle_notification` (rather than the "input idle" variant), so the
//! compositor respects idle inhibitors: video players, presentations, etc. will
//! keep the screensaver from appearing.

use std::{
    path::PathBuf,
    process::{Child, Command},
    time::Duration,
};

use anyhow::{Context, Result};
use wayland_client::{
    Connection, Dispatch, QueueHandle, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{wl_registry, wl_seat},
};
use wayland_protocols::ext::idle_notify::v1::client::{
    ext_idle_notification_v1::{self, ExtIdleNotificationV1},
    ext_idle_notifier_v1::ExtIdleNotifierV1,
};

/// Run the daemon forever.
///
/// * `timeout`   – how long the user must be idle before the saver starts.
/// * `show_args` – extra arguments forwarded to `waysaver show`.
pub fn run(timeout: Duration, show_args: Vec<String>) -> Result<()> {
    let conn = Connection::connect_to_env()
        .context("could not connect to a Wayland compositor (is WAYLAND_DISPLAY set?)")?;
    let (globals, mut queue) = registry_queue_init::<Daemon>(&conn)?;
    let qh = queue.handle();

    let notifier: ExtIdleNotifierV1 = globals.bind(&qh, 1..=1, ()).context(
        "compositor does not support ext-idle-notify-v1 (KDE Plasma 6 / KWin, Sway, Hyprland do)",
    )?;
    let seat: wl_seat::WlSeat = globals.bind(&qh, 1..=1, ()).context("no wl_seat available")?;

    let ms = u32::try_from(timeout.as_millis()).context("timeout too large")?;
    let _notification = notifier.get_idle_notification(ms, &seat, &qh, ());

    let mut daemon = Daemon {
        child: None,
        exe: std::env::current_exe().context("cannot locate own executable")?,
        show_args,
    };

    eprintln!(
        "waysaver: idle daemon running, saver starts after {}s of inactivity",
        timeout.as_secs()
    );
    loop {
        queue.blocking_dispatch(&mut daemon)?;
    }
}

struct Daemon {
    child: Option<Child>,
    exe: PathBuf,
    show_args: Vec<String>,
}

impl Daemon {
    fn start_saver(&mut self) {
        // If an old child already exited on its own, drop it.
        if let Some(child) = &mut self.child {
            if matches!(child.try_wait(), Ok(None)) {
                return; // still running
            }
            self.child = None;
        }
        match Command::new(&self.exe).arg("show").args(&self.show_args).spawn() {
            Ok(child) => self.child = Some(child),
            Err(e) => eprintln!("waysaver: failed to start saver: {e}"),
        }
    }

    fn stop_saver(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill(); // ok if it already exited
            let _ = child.wait(); // reap, avoid a zombie
        }
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.stop_saver();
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

// The remaining protocol objects have no events we care about.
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
