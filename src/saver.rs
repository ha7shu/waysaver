//! The fullscreen screensaver itself.
//!
//! Uses `wlr-layer-shell` to put one surface on the `overlay` layer of every
//! output, draws the clock into a shared-memory buffer once a second, and quits
//! on any keyboard or pointer activity.
//!
//! KWin (Plasma 6) implements `wlr-layer-shell`, as do Sway, Hyprland, river, etc.
//! GNOME's Mutter does *not*, so this program will not run there.

use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use calloop::{
    EventLoop,
    timer::{TimeoutAction, Timer},
};
use calloop_wayland_source::WaylandSource;
use chrono::{Local, Timelike};
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    delegate_registry,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability, SeatHandler, SeatState,
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers},
        pointer::{PointerEvent, PointerEventKind, PointerHandler},
        touch::TouchHandler,
    },
    shell::{
        WaylandSurface,
        wlr_layer::{
            Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
            LayerSurfaceConfigure,
        },
    },
    shm::{Shm, ShmHandler, slot::SlotPool},
};
use tiny_skia::Pixmap;
use wayland_client::{
    Connection, Dispatch, QueueHandle, delegate_noop,
    globals::registry_queue_init,
    protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface, wl_touch},
};
use wayland_protocols::wp::{
    fractional_scale::v1::client::{
        wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1,
        wp_fractional_scale_v1::{self, WpFractionalScaleV1},
    },
    viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
};

use crate::{
    battery,
    clock::{self, AmbientMode, ClockFace, ClockStyle, FlipTransition, RenderState, SecondsStyle},
};

/// Ignore input for this long after start-up, so the pointer "entering" the new
/// surface (or the key release that launched us) doesn't close it immediately.
const INPUT_GRACE: Duration = Duration::from_millis(600);

/// Duration of the smooth fade-in when `waysaver show` opens.
const FADE_IN: Duration = Duration::from_millis(550);
const FLIP_DURATION: Duration = Duration::from_millis(420);
const SEC_FLIP_DURATION: Duration = Duration::from_millis(340);
/// Hold each integer-pixel drift position before smoothly fading out, shifting,
/// and fading back in so OLED protection never causes subpixel shimmer or jolts.
const DRIFT_INTERVAL: Duration = Duration::from_secs(180);
const DRIFT_FADE_HALF: Duration = Duration::from_millis(650);
const ANIM_FRAME_INTERVAL: Duration = Duration::from_millis(16); // ~60 fps during fade/flip
const SMOOTH_FRAME_INTERVAL: Duration = Duration::from_millis(33); // ~30 fps for continuous sweep/pulse
const BATTERY_REFRESH: Duration = Duration::from_secs(30);

/// Ignore tiny pointer movement (logical pixels) so desk vibrations or optical
/// sensor jitter don't dismiss the screensaver.
const POINTER_MOVE_THRESHOLD: f64 = 10.0;

/// Run the screensaver until the user interacts with it.
pub fn run(style: ClockStyle) -> Result<()> {
    let conn = Connection::connect_to_env().context(
        "could not connect to a Wayland compositor (is WAYLAND_DISPLAY set? are you on Wayland?)",
    )?;
    let (globals, event_queue) = registry_queue_init(&conn)?;
    let qh = event_queue.handle();

    let mut event_loop: EventLoop<Saver> = EventLoop::try_new()?;
    WaylandSource::new(conn.clone(), event_queue)
        .insert(event_loop.handle())
        .map_err(|e| anyhow::anyhow!("failed to register wayland source: {e}"))?;

    let compositor = CompositorState::bind(&globals, &qh).context("wl_compositor not available")?;
    let layer_shell = LayerShell::bind(&globals, &qh).context(
        "compositor does not support wlr-layer-shell (GNOME/Mutter doesn't; KDE, Sway, Hyprland do)",
    )?;
    let shm = Shm::bind(&globals, &qh).context("wl_shm not available")?;
    let fractional_scale_mgr: Option<WpFractionalScaleManagerV1> =
        globals.bind(&qh, 1..=1, ()).ok();
    let viewporter: Option<WpViewporter> = globals.bind(&qh, 1..=1, ()).ok();
    let (fractional_scale_mgr, viewporter) = match (fractional_scale_mgr, viewporter) {
        (Some(fs), Some(vp)) => (Some(fs), Some(vp)),
        _ => (None, None),
    };

    let mut saver = Saver {
        registry_state: RegistryState::new(&globals),
        seat_state: SeatState::new(&globals, &qh),
        output_state: OutputState::new(&globals, &qh),
        compositor,
        layer_shell,
        shm,
        fractional_scale_mgr,
        viewporter,
        surfaces: Vec::new(),
        seats: Vec::new(),
        started: Instant::now(),
        fade_start: None,
        last_hms: None,
        hour_flip: None,
        minute_flip: None,
        second_flip: None,
        battery_cache: None,
        discharging: false,
        card_cache: clock::RenderCache::default(),
        exit: false,
        style,
    };

    // Drive active animations (fade-in, flip transitions) at ~60 fps, smooth
    // continuous elements (sweep hand, seconds bar, breathing colon) at ~30 fps,
    // and settle back to 1 Hz wall-clock sleep otherwise.
    event_loop
        .handle()
        .insert_source(Timer::immediate(), |_, _, saver| {
            saver.draw_all();
            TimeoutAction::ToDuration(saver.next_frame_delay())
        })
        .map_err(|e| anyhow::anyhow!("failed to register timer: {e}"))?;

    while !saver.exit {
        event_loop.dispatch(None, &mut saver)?;
    }
    Ok(())
}

/// Deterministic normalized offset in `[-1, 1]` per axis. Waypoint `0` is exact center.
fn drift_waypoint(index: u64) -> (f32, f32) {
    if index == 0 {
        (0.0, 0.0)
    } else {
        let k = index as f32;
        ((k * 1.17).sin(), (k * 0.73).sin())
    }
}

/// Compute `(drift_offset, fade_multiplier, is_animating)` for fade-relocate OLED drift.
/// Keeps the clock locked at a single position for [`DRIFT_INTERVAL`], then smoothly fades
/// out over [`DRIFT_FADE_HALF`], swaps waypoints at zero opacity, and fades back in.
fn drift_state(elapsed: Duration, enabled: bool) -> ((f32, f32), f32, bool) {
    if !enabled {
        return ((0.0, 0.0), 1.0, false);
    }
    let interval = DRIFT_INTERVAL.as_secs_f64();
    let half = DRIFT_FADE_HALF.as_secs_f64();
    let cycle = interval + half * 2.0;
    let total = elapsed.as_secs_f64();
    let idx = (total / cycle).floor() as u64;
    let t = total - idx as f64 * cycle;

    if t < interval {
        (drift_waypoint(idx), 1.0, false)
    } else if t < interval + half {
        let u = ((t - interval) / half).clamp(0.0, 1.0) as f32;
        (drift_waypoint(idx), (1.0 - u).powi(2), true)
    } else {
        let u = ((t - interval - half) / half).clamp(0.0, 1.0) as f32;
        (drift_waypoint(idx + 1), 1.0 - (1.0 - u).powi(2), true)
    }
}

fn until_next_second() -> Duration {
    let nanos = Local::now().nanosecond().min(999_999_999) as u64;
    Duration::from_nanos(1_000_000_000 - nanos) + Duration::from_millis(5)
}

struct Surface {
    layer: LayerSurface,
    fractional_scale: Option<WpFractionalScaleV1>,
    viewport: Option<WpViewport>,
    pool: Option<SlotPool>,
    pixmap: Option<Pixmap>,
    /// Logical size, as given by the compositor.
    width: u32,
    height: u32,
    scale: i32,
    /// Preferred fractional scale in 1/120 increments (`120` = 1.0×, `180` = 1.5×).
    fractional_scale_120: Option<u32>,
    configured: bool,
}

impl Surface {
    fn reset_buffers(&mut self) {
        self.pool = None;
        self.pixmap = None;
    }

    fn buffer_size(&self) -> Option<(u32, u32, bool)> {
        if self.viewport.is_some() {
            if let Some(scale_120) = self.fractional_scale_120 {
                let (pw, ph) = scaled_buffer_size(self.width, self.height, scale_120)?;
                return Some((pw, ph, true));
            }
        }
        let scale = self.scale.max(1) as u32;
        Some((self.width.checked_mul(scale)?, self.height.checked_mul(scale)?, false))
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        if let Some(fs) = self.fractional_scale.take() {
            fs.destroy();
        }
        if let Some(vp) = self.viewport.take() {
            vp.destroy();
        }
    }
}

/// Convert a logical size and a `wp-fractional-scale-v1` factor (`1/120` units)
/// to physical buffer pixels using half-up rounding.
fn scaled_buffer_size(logical_w: u32, logical_h: u32, scale_120: u32) -> Option<(u32, u32)> {
    let scale = u64::from(scale_120.max(1));
    let w = (u64::from(logical_w).checked_mul(scale)? + 60) / 120;
    let h = (u64::from(logical_h).checked_mul(scale)? + 60) / 120;
    Some((u32::try_from(w.max(1)).ok()?, u32::try_from(h.max(1)).ok()?))
}

struct SeatDevices {
    seat: wl_seat::WlSeat,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
    pointer_origin: Option<(f64, f64)>,
    touch: Option<wl_touch::WlTouch>,
}

impl SeatDevices {
    fn release_all(self) {
        if let Some(k) = self.keyboard {
            k.release();
        }
        if let Some(p) = self.pointer {
            p.release();
        }
        if let Some(t) = self.touch {
            t.release();
        }
    }
}

struct Saver {
    registry_state: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    compositor: CompositorState,
    layer_shell: LayerShell,
    shm: Shm,
    fractional_scale_mgr: Option<WpFractionalScaleManagerV1>,
    viewporter: Option<WpViewporter>,

    surfaces: Vec<Surface>,
    seats: Vec<SeatDevices>,

    started: Instant,
    fade_start: Option<Instant>,
    last_hms: Option<(u32, u32, u32)>,
    hour_flip: Option<(u32, Instant)>,
    minute_flip: Option<(u32, Instant)>,
    second_flip: Option<(u32, Instant)>,
    battery_cache: Option<(Instant, Option<String>)>,
    discharging: bool,
    card_cache: clock::RenderCache,
    exit: bool,
    style: ClockStyle,
}

impl Saver {
    fn input_armed(&self) -> bool {
        self.started.elapsed() >= INPUT_GRACE
    }

    fn quit_on_input(&mut self) {
        if self.input_armed() {
            self.exit = true;
        }
    }

    fn fade_factor(&self) -> f32 {
        if !self.style.fade {
            return 1.0;
        }
        let Some(start) = self.fade_start else { return 0.0 };
        let t = (start.elapsed().as_secs_f32() / FADE_IN.as_secs_f32()).clamp(0.0, 1.0);
        // Smooth cubic ease-out.
        1.0 - (1.0 - t).powi(3)
    }

    fn current_timer_remaining(&self) -> Option<u64> {
        self.style.timer_secs.map(|t| t.saturating_sub(self.started.elapsed().as_secs()))
    }

    fn update_flips(&mut self, now: chrono::DateTime<Local>) {
        let cur = match self.current_timer_remaining() {
            Some(rem) if rem >= 3600 => {
                ((rem / 3600).min(99) as u32, ((rem % 3600) / 60) as u32, (rem % 60) as u32)
            }
            Some(rem) => {
                let s = (rem % 60) as u32;
                ((rem / 60) as u32, s, s)
            }
            None => {
                let display_hour = if self.style.twelve_hour {
                    match now.hour() % 12 {
                        0 => 12,
                        x => x,
                    }
                } else {
                    now.hour()
                };
                (display_hour, now.minute(), now.second())
            }
        };
        let ts = Instant::now();
        if let Some((ph, pm, ps)) = self.last_hms {
            if ph != cur.0 {
                self.hour_flip = Some((ph, ts));
            }
            if pm != cur.1 {
                self.minute_flip = Some((pm, ts));
            }
            if ps != cur.2 {
                self.second_flip = Some((ps, ts));
            }
        }
        self.last_hms = Some(cur);

        // Expire finished transitions so frame pacing drops back down immediately.
        if self.hour_flip.is_some_and(|(_, at)| at.elapsed() >= FLIP_DURATION) {
            self.hour_flip = None;
        }
        if self.minute_flip.is_some_and(|(_, at)| at.elapsed() >= FLIP_DURATION) {
            self.minute_flip = None;
        }
        if self.second_flip.is_some_and(|(_, at)| at.elapsed() >= SEC_FLIP_DURATION) {
            self.second_flip = None;
        }
    }

    fn active_flip(slot: Option<(u32, Instant)>, dur: Duration) -> Option<FlipTransition> {
        let (from, at) = slot?;
        let p = at.elapsed().as_secs_f32() / dur.as_secs_f32();
        if p >= 1.0 { None } else { Some(FlipTransition { from, progress: p }) }
    }

    fn render_state(&self, now: chrono::DateTime<Local>) -> RenderState {
        let elapsed = self.started.elapsed();
        let (drift, drift_fade, _) = drift_state(elapsed, self.style.drift);
        let timer_remaining = self.current_timer_remaining();
        RenderState {
            fade: self.fade_factor() * drift_fade,
            drift,
            sec_frac: now.second() as f32 + now.nanosecond() as f32 / 1_000_000_000.0,
            anim_secs: elapsed.as_secs_f32(),
            hour_flip: (self.style.face == ClockFace::Flip)
                .then(|| Self::active_flip(self.hour_flip, FLIP_DURATION))
                .flatten(),
            minute_flip: (self.style.face == ClockFace::Flip)
                .then(|| Self::active_flip(self.minute_flip, FLIP_DURATION))
                .flatten(),
            second_flip: (self.style.seconds == SecondsStyle::Flip)
                .then(|| Self::active_flip(self.second_flip, SEC_FLIP_DURATION))
                .flatten(),
            timer_remaining,
        }
    }

    fn next_frame_delay(&self) -> Duration {
        let (_, _, drift_animating) = drift_state(self.started.elapsed(), self.style.drift);
        let high_fps = drift_animating
            || (self.style.fade && self.fade_start.is_some() && self.fade_factor() < 1.0)
            || (self.style.face == ClockFace::Flip
                && (self.hour_flip.is_some() || self.minute_flip.is_some()))
            || (self.style.seconds == SecondsStyle::Flip && self.second_flip.is_some());
        if high_fps {
            return ANIM_FRAME_INTERVAL;
        }
        let timer_done = self
            .style
            .timer_secs
            .is_some_and(|t| t.saturating_sub(self.started.elapsed().as_secs()) == 0);
        if timer_done {
            return SMOOTH_FRAME_INTERVAL;
        }
        // Drop continuous 30 fps animations to 1 Hz while discharging on battery to save power.
        if self.discharging {
            return until_next_second();
        }
        let continuous = self.style.seconds == SecondsStyle::Bar
            || self.style.ambient == AmbientMode::Stars
            || (self.style.pulse_colon
                && matches!(self.style.face, ClockFace::SevenSeg | ClockFace::Minimal));
        if continuous { SMOOTH_FRAME_INTERVAL } else { until_next_second() }
    }

    fn refresh_battery_cache(&mut self) {
        let stale = match &self.battery_cache {
            Some((at, _)) => at.elapsed() >= BATTERY_REFRESH,
            None => true,
        };
        if stale {
            let info = battery::read();
            self.discharging = info.as_ref().is_some_and(|b| b.discharging);
            let label = if self.style.show_battery { info.map(|b| b.label()) } else { None };
            self.battery_cache = Some((Instant::now(), label));
        }
    }

    fn prepare_frame(&mut self) -> (chrono::DateTime<Local>, RenderState) {
        let now = Local::now();
        self.update_flips(now);
        let rs = self.render_state(now);
        self.refresh_battery_cache();
        (now, rs)
    }

    fn draw_all(&mut self) {
        if self.surfaces.is_empty() {
            return;
        }
        let (now, rs) = self.prepare_frame();
        let bat = if self.style.show_battery {
            self.battery_cache.as_ref().and_then(|(_, label)| label.as_deref())
        } else {
            None
        };
        for s in &mut self.surfaces {
            draw_surface(s, &self.shm, now, &self.style, &rs, bat, &mut self.card_cache);
        }
    }

    fn draw_by_surface(&mut self, wl: &wl_surface::WlSurface) {
        let (now, rs) = self.prepare_frame();
        let bat = if self.style.show_battery {
            self.battery_cache.as_ref().and_then(|(_, label)| label.as_deref())
        } else {
            None
        };
        if let Some(s) = self.surfaces.iter_mut().find(|s| s.layer.wl_surface() == wl) {
            draw_surface(s, &self.shm, now, &self.style, &rs, bat, &mut self.card_cache);
        }
    }

    fn find_surface(&mut self, wl: &wl_surface::WlSurface) -> Option<&mut Surface> {
        self.surfaces.iter_mut().find(|s| s.layer.wl_surface() == wl)
    }
}

fn draw_surface(
    s: &mut Surface,
    shm: &Shm,
    now: chrono::DateTime<Local>,
    style: &ClockStyle,
    rs: &RenderState,
    battery: Option<&str>,
    card_cache: &mut clock::RenderCache,
) {
    if !s.configured || s.width == 0 || s.height == 0 {
        return;
    }
    let Some((pw, ph, use_viewport)) = s.buffer_size() else { return };
    let (Ok(pw_i32), Ok(ph_i32)) = (i32::try_from(pw), i32::try_from(ph)) else {
        return;
    };
    let (Ok(lw_i32), Ok(lh_i32)) = (i32::try_from(s.width), i32::try_from(s.height)) else {
        return;
    };
    let Some(stride_usize) = (pw as usize).checked_mul(4) else {
        return;
    };
    let (Ok(stride), Some(buf_len)) =
        (i32::try_from(stride_usize), stride_usize.checked_mul(ph as usize))
    else {
        return;
    };

    let pool = match s.pool.as_mut() {
        Some(pool) => pool,
        None => {
            let Ok(pool) = SlotPool::new(buf_len, shm) else { return };
            s.pool.insert(pool)
        }
    };
    let Ok((buffer, canvas)) = pool.create_buffer(pw_i32, ph_i32, stride, wl_shm::Format::Argb8888)
    else {
        return;
    };

    let pixmap = match s.pixmap.as_mut() {
        Some(pm) if pm.width() == pw && pm.height() == ph => pm,
        _ => {
            let Some(pm) = Pixmap::new(pw, ph) else { return };
            s.pixmap.insert(pm)
        }
    };
    clock::render_frame_with_cache(pixmap, now, style, rs, battery, card_cache);

    copy_rgba_to_argb8888(pixmap.data(), canvas);

    let surface = s.layer.wl_surface();
    if use_viewport {
        if let Some(vp) = &s.viewport {
            surface.set_buffer_scale(1);
            vp.set_destination(lw_i32, lh_i32);
        }
    } else {
        surface.set_buffer_scale(s.scale.max(1));
    }
    surface.damage_buffer(0, 0, pw_i32, ph_i32);
    if buffer.attach_to(surface).is_err() {
        return;
    }
    s.layer.commit();
}

/// Convert premultiplied RGBA (`tiny-skia`) to native-endian `wl_shm::Format::Argb8888`.
fn copy_rgba_to_argb8888(src: &[u8], dst: &mut [u8]) {
    for (out, px) in dst.chunks_exact_mut(4).zip(src.chunks_exact(4)) {
        #[cfg(target_endian = "little")]
        out.copy_from_slice(&[px[2], px[1], px[0], px[3]]);
        #[cfg(target_endian = "big")]
        out.copy_from_slice(&[px[3], px[0], px[1], px[2]]);
    }
}

// ---------------------------------------------------------------------------
// Output handling: one overlay surface per monitor (including hot-plugged ones).
// ---------------------------------------------------------------------------

impl OutputHandler for Saver {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }

    fn new_output(&mut self, _: &Connection, qh: &QueueHandle<Self>, output: wl_output::WlOutput) {
        let surface = self.compositor.create_surface(qh);
        let layer = self.layer_shell.create_layer_surface(
            qh,
            surface,
            Layer::Overlay,
            Some("waysaver"),
            Some(&output),
        );
        layer.set_anchor(Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT);
        layer.set_size(0, 0); // 0,0 = let the compositor size us to the output
        layer.set_exclusive_zone(-1); // cover panels instead of making room for them
        layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
        // Attach fractional-scale & viewport before the initial commit so the compositor
        // can send `preferred_scale` together with the very first `configure` event.
        let (fractional_scale, viewport) = match (&self.fractional_scale_mgr, &self.viewporter) {
            (Some(mgr), Some(viewporter)) => {
                let wl = layer.wl_surface();
                let fs = mgr.get_fractional_scale(wl, qh, wl.clone());
                let vp = viewporter.get_viewport(wl, qh, ());
                (Some(fs), Some(vp))
            }
            _ => (None, None),
        };
        layer.commit();

        self.surfaces.push(Surface {
            layer,
            fractional_scale,
            viewport,
            pool: None,
            pixmap: None,
            width: 0,
            height: 0,
            scale: 1,
            fractional_scale_120: None,
            configured: false,
        });
    }

    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}

    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {
        // Surfaces whose output vanished get a `closed` event from the compositor.
    }
}

impl LayerShellHandler for Saver {
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, layer: &LayerSurface) {
        self.surfaces.retain(|s| s.layer.wl_surface() != layer.wl_surface());
        if self.surfaces.is_empty() {
            self.exit = true;
        }
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _serial: u32,
    ) {
        if let Some(s) = self.find_surface(layer.wl_surface()) {
            let (w, h) = configure.new_size;
            if (s.width, s.height) != (w, h) {
                s.reset_buffers();
            }
            s.width = w;
            s.height = h;
            s.configured = true;
            if self.fade_start.is_none() && w > 0 && h > 0 {
                self.fade_start = Some(Instant::now());
            }
        }
        self.draw_by_surface(layer.wl_surface());
    }
}

impl CompositorHandler for Saver {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        new_factor: i32,
    ) {
        let new_scale = new_factor.max(1);
        let mut changed = false;
        if let Some(s) = self.find_surface(surface) {
            if s.scale != new_scale {
                s.scale = new_scale;
                if s.fractional_scale_120.is_none() {
                    s.reset_buffers();
                    changed = true;
                }
            }
        }
        if changed {
            self.draw_by_surface(surface);
        }
    }

    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }

    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {}

    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl ShmHandler for Saver {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

// ---------------------------------------------------------------------------
// Input: any key press, mouse movement, click or scroll ends the screensaver.
// ---------------------------------------------------------------------------

impl SeatHandler for Saver {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}

    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        let idx = match self.seats.iter().position(|s| s.seat == seat) {
            Some(i) => i,
            None => {
                self.seats.push(SeatDevices {
                    seat: seat.clone(),
                    keyboard: None,
                    pointer: None,
                    pointer_origin: None,
                    touch: None,
                });
                self.seats.len() - 1
            }
        };
        match capability {
            Capability::Keyboard if self.seats[idx].keyboard.is_none() => {
                self.seats[idx].keyboard = self.seat_state.get_keyboard(qh, &seat, None).ok();
            }
            Capability::Pointer if self.seats[idx].pointer.is_none() => {
                self.seats[idx].pointer = self.seat_state.get_pointer(qh, &seat).ok();
            }
            Capability::Touch if self.seats[idx].touch.is_none() => {
                self.seats[idx].touch = self.seat_state.get_touch(qh, &seat).ok();
            }
            _ => {}
        }
    }

    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        let Some(devices) = self.seats.iter_mut().find(|s| s.seat == seat) else {
            return;
        };
        match capability {
            Capability::Keyboard => {
                if let Some(k) = devices.keyboard.take() {
                    k.release();
                }
            }
            Capability::Pointer => {
                devices.pointer_origin = None;
                if let Some(p) = devices.pointer.take() {
                    p.release();
                }
            }
            Capability::Touch => {
                if let Some(t) = devices.touch.take() {
                    t.release();
                }
            }
            _ => {}
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, seat: wl_seat::WlSeat) {
        if let Some(idx) = self.seats.iter().position(|s| s.seat == seat) {
            self.seats.swap_remove(idx).release_all();
        }
    }
}

impl KeyboardHandler for Saver {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: &wl_surface::WlSurface,
        _: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
    }

    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: &wl_surface::WlSurface,
        _: u32,
    ) {
    }

    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        _: KeyEvent,
    ) {
        self.quit_on_input();
    }

    fn repeat_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        _: KeyEvent,
    ) {
    }

    fn release_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        _: KeyEvent,
    ) {
    }

    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        _: Modifiers,
        _: RawModifiers,
        _: u32,
    ) {
    }
}

impl PointerHandler for Saver {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        pointer: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        for event in events {
            match event.kind {
                // Hide the cursor while the screensaver is up and anchor motion here.
                PointerEventKind::Enter { serial } => {
                    pointer.set_cursor(serial, None, 0, 0);
                    if let Some(s) =
                        self.seats.iter_mut().find(|s| s.pointer.as_ref() == Some(pointer))
                    {
                        s.pointer_origin = Some(event.position);
                    }
                }
                PointerEventKind::Leave { .. } => {
                    if let Some(s) =
                        self.seats.iter_mut().find(|s| s.pointer.as_ref() == Some(pointer))
                    {
                        s.pointer_origin = None;
                    }
                }
                PointerEventKind::Motion { .. } => {
                    let armed = self.input_armed();
                    let moved = if let Some(s) =
                        self.seats.iter_mut().find(|s| s.pointer.as_ref() == Some(pointer))
                    {
                        match s.pointer_origin {
                            Some(origin) if armed => exceeded_pointer_threshold(
                                origin,
                                event.position,
                                POINTER_MOVE_THRESHOLD,
                            ),
                            _ => {
                                s.pointer_origin = Some(event.position);
                                false
                            }
                        }
                    } else {
                        armed
                    };
                    if moved {
                        self.quit_on_input();
                    }
                }
                PointerEventKind::Press { .. } | PointerEventKind::Axis { .. } => {
                    self.quit_on_input();
                }
                PointerEventKind::Release { .. } => {}
            }
        }
    }
}

fn exceeded_pointer_threshold(origin: (f64, f64), pos: (f64, f64), threshold: f64) -> bool {
    let dx = pos.0 - origin.0;
    let dy = pos.1 - origin.1;
    dx * dx + dy * dy >= threshold * threshold
}

impl TouchHandler for Saver {
    fn down(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_touch::WlTouch,
        _: u32,
        _: u32,
        _: wl_surface::WlSurface,
        _: i32,
        _: (f64, f64),
    ) {
        self.quit_on_input();
    }

    fn up(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_touch::WlTouch,
        _: u32,
        _: u32,
        _: i32,
    ) {
    }

    fn motion(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_touch::WlTouch,
        _: u32,
        _: i32,
        _: (f64, f64),
    ) {
    }

    fn shape(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_touch::WlTouch,
        _: i32,
        _: f64,
        _: f64,
    ) {
    }

    fn orientation(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_touch::WlTouch,
        _: i32,
        _: f64,
    ) {
    }

    fn cancel(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_touch::WlTouch) {}
}

impl Dispatch<WpFractionalScaleV1, wl_surface::WlSurface> for Saver {
    fn event(
        state: &mut Self,
        _: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        surface: &wl_surface::WlSurface,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            if scale == 0 {
                return;
            }
            let mut changed = false;
            if let Some(s) = state.find_surface(surface) {
                if s.fractional_scale_120 != Some(scale) {
                    s.fractional_scale_120 = Some(scale);
                    s.reset_buffers();
                    changed = true;
                }
            }
            if changed {
                state.draw_by_surface(surface);
            }
        }
    }
}

delegate_noop!(Saver: ignore WpFractionalScaleManagerV1);
delegate_noop!(Saver: ignore WpViewporter);
delegate_noop!(Saver: ignore WpViewport);

smithay_client_toolkit::delegate_dispatch2!(Saver);
delegate_registry!(Saver);

impl ProvidesRegistryState for Saver {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState, SeatState];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointer_deadzone_ignores_jitter_and_catches_real_moves() {
        assert!(!exceeded_pointer_threshold((100.0, 100.0), (103.0, 104.0), 10.0));
        assert!(!exceeded_pointer_threshold((100.0, 100.0), (109.9, 100.0), 10.0));
        assert!(exceeded_pointer_threshold((100.0, 100.0), (110.0, 100.0), 10.0));
        assert!(exceeded_pointer_threshold((100.0, 100.0), (106.0, 108.0), 10.0));
    }

    #[test]
    fn converts_rgba_to_argb8888() {
        let src = [10, 20, 30, 255, 1, 2, 3, 128];
        let mut dst = [0u8; 8];
        copy_rgba_to_argb8888(&src, &mut dst);
        let first = u32::from_ne_bytes(dst[0..4].try_into().unwrap());
        let second = u32::from_ne_bytes(dst[4..8].try_into().unwrap());
        assert_eq!(first, 0xff_0a_14_1e);
        assert_eq!(second, 0x80_01_02_03);
    }

    #[test]
    fn scales_logical_dimensions_with_fractional_scale_120() {
        assert_eq!(scaled_buffer_size(1920, 1080, 120), Some((1920, 1080)));
        assert_eq!(scaled_buffer_size(1920, 1080, 150), Some((2400, 1350)));
        assert_eq!(scaled_buffer_size(1920, 1080, 180), Some((2880, 1620)));
        assert_eq!(scaled_buffer_size(1920, 1080, 210), Some((3360, 1890)));
        // Half-pixel rounds up (`1366 * 150 / 120 = 1707.5` -> `1708`).
        assert_eq!(scaled_buffer_size(1366, 768, 150), Some((1708, 960)));
    }

    #[test]
    fn drift_holds_position_then_fades_out_relocates_and_fades_in() {
        assert_eq!(drift_state(Duration::ZERO, true), ((0.0, 0.0), 1.0, false));
        assert_eq!(drift_state(Duration::from_secs(179), true), ((0.0, 0.0), 1.0, false));
        assert_eq!(drift_state(Duration::from_secs(181), false), ((0.0, 0.0), 1.0, false));

        // Mid fade-out: still at center, partially faded, animating at 60 fps.
        let (d_out, f_out, a_out) = drift_state(Duration::from_millis(180_325), true);
        assert_eq!(d_out, (0.0, 0.0));
        assert!(f_out > 0.0 && f_out < 1.0);
        assert!(a_out);

        // Exact swap point: opacity is zero when moving to waypoint 1.
        let wp1 = drift_waypoint(1);
        assert_ne!(wp1, (0.0, 0.0));
        let (d_swap, f_swap, a_swap) = drift_state(Duration::from_millis(180_650), true);
        assert_eq!(d_swap, wp1);
        assert!(f_swap < 0.001);
        assert!(a_swap);

        // Mid fade-in: already at waypoint 1, fading back up.
        let (d_in, f_in, a_in) = drift_state(Duration::from_millis(180_975), true);
        assert_eq!(d_in, wp1);
        assert!(f_in > 0.0 && f_in < 1.0);
        assert!(a_in);

        // Settled at waypoint 1: steady again.
        assert_eq!(drift_state(Duration::from_secs(182), true), (wp1, 1.0, false));
    }
}
