// Based on https://github.com/aevyrie/bevy_framepace
//
// MIT License

// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:

// The above copyright notice and this permission notice shall be included in all
// copies or substantial portions of the Software.

// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
// AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
// SOFTWARE.
//
//! Frame limiter that paces engine frames to the DMX output schedule, adapted from
//! `bevy_framepace`.
//!
//! # How it works
//!
//! The engine sleeps before each frame instead of running as fast as it can. Sleeping as late as
//! possible keeps the time from receiving input to sending the resulting DMX short, even at a
//! low frame rate, and saves power:
//!
//! ```none
//!           /-- latency --\                     /-- latency --\
//!  sleep -> input -> render -> send -> sleep -> input -> render -> send
//! ```
//!
//! Render frames start a short lead before each tick of the shared grid from
//! [`nightfall_service_host::tick_grid`], which the DMX output workers transmit on, so each
//! transmission carries the render that just finished. The lead follows recent render times. A
//! [`FrameWaker`] wake (sent when a command or control input arrives) ends the sleep early and
//! starts an input-only frame (see [`RenderPass`]): it handles the input and acknowledges it
//! without rendering, and leaves the pending render tick in place.

#![warn(missing_docs)]

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicI64, Ordering},
    },
    time::{Duration, Instant},
};

use bevy_app::prelude::*;
use bevy_diagnostic::{Diagnostic, DiagnosticPath, Diagnostics, RegisterDiagnostic};
use bevy_ecs::prelude::*;
use bevy_reflect::prelude::*;
use nightfall_engine::prelude::*;
#[cfg(not(target_arch = "wasm32"))]
use nightfall_service_host::prelude::next_grid_tick;

/// Prelude for ergonomic imports
pub mod prelude {
    pub use crate::FramePaceStats;
    pub use crate::FramepacePlugin;
    pub use crate::FramepaceSettings;
    pub use crate::Limiter;
}

/// Last render frame's work time, in milliseconds.
pub const FRAMEPACE_FRAME_TIME_MS: DiagnosticPath =
    DiagnosticPath::const_new("framepace/frame_time_ms");
/// How much longer the limiter's last sleep took than requested, in milliseconds.
pub const FRAMEPACE_OVERSLEEP_MS: DiagnosticPath =
    DiagnosticPath::const_new("framepace/oversleep_ms");
/// How far the last render frame's work exceeded the frame target, in milliseconds.
pub const FRAMEPACE_OVERRUN_MS: DiagnosticPath = DiagnosticPath::const_new("framepace/overrun_ms");

/// Adds framepacing and framelimiting functionality to your [`App`].
#[derive(Debug, Clone, Component)]
pub struct FramepacePlugin;
impl Plugin for FramepacePlugin {
    fn build(&self, app: &mut App) {
        tracing::debug!("Registering FramepacePlugin");
        app.register_type::<FramepaceSettings>();

        let settings = FramepaceSettings::default();
        let stats = FramePaceStats::default();

        app.insert_resource(settings);
        app.insert_resource(FrameTimer::default());
        app.insert_resource(stats.clone());
        app.register_diagnostic(Diagnostic::new(FRAMEPACE_FRAME_TIME_MS).with_suffix(" ms"))
            .register_diagnostic(Diagnostic::new(FRAMEPACE_OVERSLEEP_MS).with_suffix(" ms"))
            .register_diagnostic(Diagnostic::new(FRAMEPACE_OVERRUN_MS).with_suffix(" ms"));
        app.add_systems(ApplyCommands, handle_events.in_set(EventHandling));
        app.add_systems(
            PostUpdate,
            (record_framepace_diagnostics, framerate_limiter)
                .chain()
                .after(CommandFeedbackEgress),
        );
    }
}

/// Records the limiter's last measurements as diagnostics, before it sleeps again.
fn record_framepace_diagnostics(stats: Res<FramePaceStats>, mut diagnostics: Diagnostics) {
    for (path, value) in [
        (&FRAMEPACE_FRAME_TIME_MS, stats.frametime()),
        (&FRAMEPACE_OVERSLEEP_MS, stats.oversleep()),
        (&FRAMEPACE_OVERRUN_MS, stats.overrun()),
    ] {
        if let Some(value) = value {
            diagnostics.add_measurement(path, || value.as_secs_f64() * 1000.0);
        }
    }
}

/// Handles engine commands to update framepace settings.
pub fn handle_events(
    mut events: MessageReader<CommandEnvelope<EngineCommand>>,
    mut framepace: ResMut<FramepaceSettings>,
    mut responder: CommandResponder,
) {
    for event in events.read() {
        if let EngineCommand::SetFps(fps) = &event.command {
            if *fps == 0 {
                tracing::debug!("Disabling frame target (unlimited fps)");
                framepace.limiter = Limiter::Off;
            } else {
                tracing::debug!("Setting frame target to {} fps", fps);
                framepace.limiter = Limiter::from_framerate(*fps as f64);
            }
            if let Err(error) = responder.succeed(event.command_id) {
                tracing::error!(command_id = %event.command_id, %error, "set_fps_completion_failed");
            }
        }
    }
}

/// Framepacing plugin configuration.
#[derive(Debug, Clone, Resource, Reflect)]
#[reflect(Resource)]
pub struct FramepaceSettings {
    /// Configures the framerate limiting strategy.
    pub limiter: Limiter,
}
impl FramepaceSettings {
    /// Builds plugin settings with the specified [`Limiter`] configuration.
    pub fn with_limiter(mut self, limiter: Limiter) -> Self {
        self.limiter = limiter;
        self
    }
}
impl Default for FramepaceSettings {
    fn default() -> FramepaceSettings {
        FramepaceSettings {
            limiter: Limiter::Off,
        }
    }
}

/// Configures the framelimiting technique for the app.
#[derive(Debug, Default, Clone, PartialEq, Eq, Reflect)]
pub enum Limiter {
    /// Set a fixed manual frametime limit. This should be greater than the monitors frametime
    /// (`1.0 / monitor frequency`).
    Manual(Duration),
    /// Disables frame limiting
    #[default]
    Off,
}

impl Limiter {
    /// Returns `true` if the [`Limiter`] is enabled.
    pub fn is_enabled(&self) -> bool {
        !matches!(self, Limiter::Off)
    }

    /// Constructs a new [`Limiter`] from the provided `framerate`.
    pub fn from_framerate(framerate: f64) -> Self {
        Limiter::Manual(Duration::from_secs_f64(1.0 / framerate))
    }
}

impl std::fmt::Display for Limiter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Limiter::Manual(t) => write!(f, "{:.2} fps", 1.0 / t.as_secs_f32()),
            Limiter::Off => write!(f, "Off"),
        }
    }
}

/// Current frametime limit based on settings and monitor refresh rate.
#[derive(Debug, Default, Clone, Resource)]
pub struct FrametimeLimit(pub Arc<Mutex<Duration>>);

/// Earliest an early (input-only) frame may start after the previous frame started.
///
/// Bounds what a burst of input can cost to a few extra frames per tick. Input-only frames skip
/// rendering, so they are short and this can be small.
#[cfg(not(target_arch = "wasm32"))]
const EARLY_FRAME_MIN_INTERVAL: Duration = Duration::from_millis(2);

/// A wake closer than this to the next render start waits for the render instead of starting an
/// input-only frame.
#[cfg(not(target_arch = "wasm32"))]
const INPUT_FRAME_CUTOFF: Duration = Duration::from_millis(3);

/// Shortest time a render frame starts before its grid tick.
#[cfg(not(target_arch = "wasm32"))]
const MIN_RENDER_LEAD: Duration = Duration::from_millis(2);

/// Margin added to the recent render time when choosing how early a render frame starts.
#[cfg(not(target_arch = "wasm32"))]
const RENDER_LEAD_MARGIN: Duration = Duration::from_millis(1);

/// Returns how long before its grid tick a render frame starts, so it usually finishes before
/// the DMX output workers send on that tick.
///
/// Twice the recent render time plus [`RENDER_LEAD_MARGIN`] absorbs normal variation; a render
/// that still runs past the tick goes out on the following one. The lead is kept between
/// [`MIN_RENDER_LEAD`] and nine tenths of the frame period, so a heavy show can spend nearly the
/// whole period rendering and still reach its tick. A longer lead makes the render use older
/// input, which is why light renders keep a short one.
#[cfg(not(target_arch = "wasm32"))]
fn render_lead(frame_target: Duration, recent_render_time: Duration) -> Duration {
    (recent_render_time * 2 + RENDER_LEAD_MARGIN)
        .max(MIN_RENDER_LEAD)
        .min(frame_target * 9 / 10)
}

/// Final stretch before a tick that is slept with `spin_sleep`, so regular frames start
/// precisely on the tick. A wake arriving inside it waits for the tick.
#[cfg(not(target_arch = "wasm32"))]
const SPIN_TAIL: Duration = Duration::from_millis(2);

/// Final stretch before a tick that is not left to the condition variable wait.
///
/// On Windows that wait is only as precise as the system timer (about 15.6 ms by default), so
/// the stretch between this and [`SPIN_TAIL`] is slept in short high-resolution native sleeps
/// that check for wakes in between.
#[cfg(windows)]
const PRECISE_TAIL: Duration = Duration::from_millis(16);
#[cfg(not(any(windows, target_arch = "wasm32")))]
const PRECISE_TAIL: Duration = SPIN_TAIL;

/// Native sleep slice used to poll for wakes between [`PRECISE_TAIL`] and [`SPIN_TAIL`].
#[cfg(not(target_arch = "wasm32"))]
const WAKE_POLL_INTERVAL: Duration = Duration::from_millis(1);

/// Tracks when the current frame started and which grid tick the next render frame is for.
#[derive(Debug, Clone, Resource)]
pub struct FrameTimer {
    /// When the current frame started, after the previous limiter sleep.
    frame_start: Instant,
    /// Grid tick the next render frame renders for, with the period it was computed for. The
    /// frame starts the current render lead before it.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    next_tick: Option<(Instant, Duration)>,
    /// Whether the current frame renders.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    rendering: bool,
    /// Moving average of render frame durations, which sets the render lead.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    render_time: Duration,
    /// [`FrameWaker`] generation observed when the current frame started. A newer generation
    /// means a command arrived since, so the next frame starts early. `None` until the first
    /// frame, so wakes from before this world existed do not start an early frame.
    seen_wake: Option<u64>,
    /// Whether [`RenderPass`] currently holds an output tick written by the limiter.
    output_scheduled: bool,
}
impl Default for FrameTimer {
    fn default() -> Self {
        FrameTimer {
            frame_start: Instant::now(),
            next_tick: None,
            rendering: true,
            render_time: Duration::ZERO,
            seen_wake: None,
            output_scheduled: false,
        }
    }
}

/// Holds frame time measurements for framepacing diagnostics
#[derive(Clone, Debug, Resource)]
pub struct FramePaceStats {
    frametime: Arc<Mutex<Duration>>,
    oversleep: Arc<Mutex<Duration>>,
    overrun: Arc<Mutex<Duration>>,
    /// EMA of sleep error (actual - requested) in nanoseconds.
    avg_sleep_error_ns: Arc<AtomicI64>,
}

impl Default for FramePaceStats {
    fn default() -> Self {
        FramePaceStats {
            frametime: Arc::new(Mutex::new(Duration::ZERO)),
            oversleep: Arc::new(Mutex::new(Duration::ZERO)),
            overrun: Arc::new(Mutex::new(Duration::ZERO)),
            avg_sleep_error_ns: Arc::new(AtomicI64::new(0)),
        }
    }
}

impl FramePaceStats {
    /// Returns the frame time duration, or None if the lock cannot be acquired
    pub fn frametime(&self) -> Option<Duration> {
        self.frametime.try_lock().ok().map(|guard| *guard)
    }

    /// Returns how much longer the limiter's last sleep took than it requested, or None if the
    /// lock cannot be acquired. This is zero when the limiter did not need to sleep.
    pub fn oversleep(&self) -> Option<Duration> {
        self.oversleep.try_lock().ok().map(|guard| *guard)
    }

    /// Returns how far the last frame's work exceeded the frame target, or None if the lock cannot
    /// be acquired. This is zero when the frame fit its budget or the limiter is off.
    pub fn overrun(&self) -> Option<Duration> {
        self.overrun.try_lock().ok().map(|guard| *guard)
    }

    /// Returns the current EMA sleep error in nanoseconds.
    pub fn avg_sleep_error_ns(&self) -> i64 {
        self.avg_sleep_error_ns.load(Ordering::Relaxed)
    }
}

/// Accurately sleeps until the next tick, or until a command wakes the engine.
///
/// The `spin_sleep` dependency makes it possible to get extremely accurate sleep times across
/// platforms. Using `std::thread::sleep()` will not be precise enough, especially windows. Using a
/// spin lock, even with `std::hint::spin_loop()`, will result in significant power usage.
///
/// `spin_sleep` sleeps as long as possible given the platform's sleep accuracy, and spins for the
/// remainder. The dependency is however not WASM compatible, which is fine, because frame limiting
/// should not be used in a browser; this would compete with the browser's frame limiter.
///
/// Render frames start [`render_lead`] before each tick of the grid shared with DMX output (see
/// [`nightfall_service_host::tick_grid`]). A [`FrameWaker`] wake newer than the one observed at
/// the start of this frame starts an input-only frame early, no sooner than
/// [`EARLY_FRAME_MIN_INTERVAL`] after this one started, and leaves the pending render tick in
/// place. The kind of the next frame is recorded in [`RenderPass`]; without a limit every frame
/// renders.
#[allow(unused_variables, unused_mut)]
fn framerate_limiter(
    mut timer: ResMut<FrameTimer>,
    stats: Res<FramePaceStats>,
    settings: Res<FramepaceSettings>,
    waker: Option<Res<FrameWaker>>,
    render_pass: Option<ResMut<RenderPass>>,
) {
    let frame_target = match settings.limiter {
        Limiter::Manual(target) => target,
        Limiter::Off => Duration::ZERO,
    };

    let frame_time = timer.frame_start.elapsed();
    let mut oversleep = Duration::ZERO;
    let mut next_renders = true;
    // DMX output tick the next render is sent on, while the limiter schedules renders.
    let mut output_at = None;
    #[cfg(not(target_arch = "wasm32"))]
    if settings.limiter.is_enabled() {
        if timer.rendering {
            // Moving average with alpha = 1/8, so one slow render does not move the lead much.
            timer.render_time = (timer.render_time * 7 + frame_time) / 8;
        }
        let lead = render_lead(frame_target, timer.render_time);
        let tick = match timer.next_tick {
            Some((tick, period)) if period == frame_target => tick,
            _ => next_grid_tick(frame_target, timer.frame_start + lead),
        };
        let render_start = tick.checked_sub(lead).unwrap_or(tick);

        // Read EMA of previous sleep error (ns). We'll treat negative avg as zero compensation.
        let avg_err_ns = stats.avg_sleep_error_ns.load(Ordering::Relaxed);
        let compensation = if avg_err_ns > 0 {
            Duration::from_nanos(avg_err_ns as u64)
        } else {
            Duration::ZERO
        };

        // Compensate the wake-up time by the EMA of previous sleep error.
        let wake_at = render_start
            .checked_sub(compensation)
            .unwrap_or(render_start);
        let before_sleep = Instant::now();
        let woke_early = sleep_until_tick_or_wake(
            wake_at,
            timer.frame_start + EARLY_FRAME_MIN_INTERVAL,
            waker.as_deref(),
            timer
                .seen_wake
                .or_else(|| waker.as_deref().map(FrameWaker::generation))
                .unwrap_or_default(),
        );
        let after_sleep = Instant::now();

        next_renders = !woke_early;
        if woke_early {
            timer.next_tick = Some((tick, frame_target));
        } else {
            output_at = Some(tick);
            // Planned from the tick this frame rendered for, not its start, so a shrinking lead
            // cannot plan a second render for the same tick.
            timer.next_tick = Some((
                next_grid_tick(frame_target, tick.max(after_sleep + lead)),
                frame_target,
            ));
            if before_sleep < wake_at {
                oversleep = after_sleep.saturating_duration_since(wake_at);

                // Update EMA of sleep error (actual - requested) in ns using integer alpha=1/5.
                let error = after_sleep.duration_since(before_sleep).as_nanos() as i64
                    - wake_at.duration_since(before_sleep).as_nanos() as i64;
                let old = stats.avg_sleep_error_ns.load(Ordering::Relaxed);
                let new = old + ((error - old) / 5); // alpha ~= 0.2
                stats.avg_sleep_error_ns.store(new, Ordering::Relaxed);
            }
        }

        tracing::trace!(
            ?frame_target,
            ?frame_time,
            compensation_ns = avg_err_ns,
            woke_early,
            slept = ?after_sleep.duration_since(before_sleep),
            "Frame limiter sleep completed"
        );
    }

    let rendered = timer.rendering;
    timer.frame_start = Instant::now();
    // Only the limiter's own changes are written, so hosts without a limit can drive
    // `RenderPass` themselves.
    if let Some(mut render_pass) = render_pass {
        if next_renders != timer.rendering {
            render_pass.set_renders(next_renders);
        }
        // Cleared once when the limiter turns off, so renders fall back to the current time.
        if next_renders && (output_at.is_some() || timer.output_scheduled) {
            render_pass.set_output_at(output_at);
            timer.output_scheduled = output_at.is_some();
        }
    }
    timer.rendering = next_renders;
    timer.seen_wake = waker.as_deref().map(FrameWaker::generation);
    if let Ok(mut stat) = stats.oversleep.try_lock() {
        *stat = oversleep;
    }
    // Frame time and overrun describe render frames, so short input-only frames do not hide the
    // render cost.
    if !rendered {
        return;
    }
    if let Ok(mut frametime) = stats.frametime.try_lock() {
        *frametime = frame_time;
    }
    if let Ok(mut overrun) = stats.overrun.try_lock() {
        *overrun = if settings.limiter.is_enabled() {
            frame_time.saturating_sub(frame_target)
        } else {
            Duration::ZERO
        };
    }
}

/// Sleeps until `wake_at`, returning `true` instead once a wake newer than `seen` has arrived and
/// `earliest_early` has passed.
///
/// Most of the sleep blocks on the waker's condition variable so a wake ends it at once. The last
/// [`SPIN_TAIL`] is left to `spin_sleep` so regular frames start precisely on the tick; on
/// platforms where the condition variable is coarse, the stretch up to [`PRECISE_TAIL`] is slept
/// in [`WAKE_POLL_INTERVAL`] native sleeps.
#[cfg(not(target_arch = "wasm32"))]
fn sleep_until_tick_or_wake(
    wake_at: Instant,
    earliest_early: Instant,
    waker: Option<&FrameWaker>,
    seen: u64,
) -> bool {
    loop {
        let now = Instant::now();
        if now >= wake_at {
            return false;
        }
        let woken = waker.is_some_and(|waker| waker.generation() != seen);
        // A wake just before the render start waits for the render, which handles input too, so
        // an input-only frame cannot push the render past its DMX tick.
        let early_allowed = woken
            && wake_at.saturating_duration_since(now.max(earliest_early)) > INPUT_FRAME_CUTOFF;
        if early_allowed && now >= earliest_early {
            return true;
        }

        let until = if early_allowed {
            earliest_early.min(wake_at)
        } else {
            wake_at
        };
        let remaining = until - now;
        match waker {
            Some(waker) if !woken && remaining > PRECISE_TAIL => {
                waker.wait_timeout(seen, remaining - PRECISE_TAIL);
            }
            Some(_) if !woken && remaining > SPIN_TAIL => {
                spin_sleep::native_sleep(WAKE_POLL_INTERVAL.min(remaining - SPIN_TAIL));
            }
            _ => spin_sleep::sleep(remaining),
        }
    }
}

#[cfg(test)]
mod tests {
    use nightfall_service_host::prelude::grid_epoch;

    use super::*;

    /// Verifies that setting frame pace mutates state before completing the command.
    #[test]
    fn set_fps_mutates_and_returns_success() {
        let mut app = App::new();
        app.insert_resource(FramepaceSettings::default());
        app.init_resource::<CommandTracker>();
        app.add_message::<CommandEnvelope<EngineCommand>>();
        app.add_message::<CommandResult>();
        app.add_message::<CommandReply>();
        app.add_message::<FinishedCommand>();
        app.add_message::<CommandNoticeReply>();
        app.add_systems(Update, handle_events);
        let command = CommandEnvelope::new(
            EngineCommand::SetFps(60),
            CommandOrigin::WebUi,
            ReplyTarget::ClientBroadcast,
        );
        app.world_mut()
            .resource_mut::<CommandTracker>()
            .register(&command)
            .unwrap();
        app.world_mut().write_message(command);

        app.update();

        assert!(matches!(
            app.world().resource::<FramepaceSettings>().limiter,
            Limiter::Manual(_)
        ));
        let result = app
            .world_mut()
            .resource_mut::<Messages<CommandResult>>()
            .drain()
            .next()
            .expect("set fps should publish one result");
        assert_eq!(result.outcome, CommandOutcome::succeeded());
    }

    /// Builds an app that runs `work` of busy time each frame, followed by the frame limiter
    /// capped at `fps`.
    fn limited_app(fps: f64, work: Duration) -> App {
        let mut app = App::new();
        app.insert_resource(
            FramepaceSettings::default().with_limiter(Limiter::from_framerate(fps)),
        );
        app.insert_resource(FrameTimer::default());
        app.insert_resource(FramePaceStats::default());
        app.add_systems(Update, move || std::thread::sleep(work));
        app.add_systems(PostUpdate, framerate_limiter);
        app
    }

    /// Verifies that frames exceeding their budget report the excess as overrun, not oversleep,
    /// since the limiter requests no sleep for them.
    #[test]
    fn over_budget_frames_report_overrun_not_oversleep() {
        let mut app = limited_app(100.0, Duration::from_millis(30));
        for _ in 0..5 {
            app.update();
        }

        let stats = app.world().resource::<FramePaceStats>();
        let oversleep = stats.oversleep().unwrap();
        let overrun = stats.overrun().unwrap();
        assert!(
            oversleep < Duration::from_millis(5),
            "limiter should not sleep past an over-budget frame, got {oversleep:?}"
        );
        assert!(
            overrun >= Duration::from_millis(15),
            "30 ms of work against a 10 ms target should overrun by about 20 ms, got {overrun:?}"
        );
    }

    /// Verifies that frames within budget report no overrun, wait for the target frame time
    /// instead of free-running, and plan each next render on a later tick of the grid.
    ///
    /// The plan is checked rather than each frame's wall-clock length: on a busy machine a
    /// preempted frame skips to a later tick, and the limiter's sleep-error compensation then
    /// starts frames early, so only a loose lower bound on the elapsed time holds.
    #[test]
    fn under_budget_frames_are_paced_to_target() {
        let period = Duration::from_millis(20);
        let mut app = limited_app(50.0, Duration::from_millis(2));
        app.update();

        let frames = 10;
        let mut planned = Vec::with_capacity(frames);
        let start = Instant::now();
        for _ in 0..frames {
            app.update();
            let (tick, _) = app.world().resource::<FrameTimer>().next_tick.unwrap();
            planned.push(tick);
        }
        let elapsed = start.elapsed();

        let stats = app.world().resource::<FramePaceStats>();
        assert_eq!(stats.overrun().unwrap(), Duration::ZERO);
        let slots: Vec<Duration> = planned
            .iter()
            .map(|tick| tick.saturating_duration_since(grid_epoch()))
            .collect();
        assert!(
            slots
                .iter()
                .all(|slot| slot.as_nanos() % period.as_nanos() == 0)
                && slots.windows(2).all(|pair| pair[0] < pair[1]),
            "each frame should plan its render for a later grid tick, got {slots:?}"
        );
        let next_tick_gaps = slots
            .windows(2)
            .filter(|pair| pair[1] - pair[0] == period)
            .count();
        assert!(
            next_tick_gaps * 2 > slots.len() - 1,
            "most frames should plan the very next grid tick, got {slots:?}"
        );
        let paced_at_least = period * frames as u32 / 2;
        assert!(
            elapsed >= paced_at_least,
            "{frames} frames of 2 ms work should be paced to about 20 ms each, took {elapsed:?}"
        );
    }

    /// Builds a limited app with no per-frame work whose limiter listens to a [`FrameWaker`].
    fn wakeable_app(fps: f64) -> (App, FrameWaker) {
        let mut app = limited_app(fps, Duration::ZERO);
        let waker = FrameWaker::default();
        app.insert_resource(waker.clone());
        (app, waker)
    }

    /// Verifies that a wake ends the limiter sleep early and that the pending tick is kept, so the
    /// following regular frame still starts on the original grid.
    ///
    /// The kept tick is checked on the limiter's plan, since when the following frame actually
    /// starts depends on how promptly the OS resumes the thread.
    #[test]
    fn wake_starts_frame_early_without_moving_the_tick() {
        let (mut app, waker) = wakeable_app(10.0);
        app.update();

        let planned = app.world().resource::<FrameTimer>().next_tick;
        let start = Instant::now();
        let remote = waker.clone();
        let handle = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            remote.wake();
        });
        app.update();
        let early = start.elapsed();
        handle.join().expect("waking thread should finish");
        assert!(
            early < Duration::from_millis(90),
            "a wake 20 ms into a 100 ms sleep should end it early, took {early:?}"
        );
        assert_eq!(
            app.world().resource::<FrameTimer>().next_tick,
            planned,
            "an early frame should keep the pending render tick"
        );
    }

    /// Verifies that a wake already pending when the limiter runs still waits out the minimum
    /// interval after the previous frame started.
    ///
    /// The interval is measured from the limiter's recorded frame start, so a scheduler stall
    /// on the test thread between frames cannot shorten the measured wait.
    #[test]
    fn early_frames_respect_minimum_interval() {
        let (mut app, waker) = wakeable_app(10.0);
        app.update();

        let start = app.world().resource::<FrameTimer>().frame_start;
        waker.wake();
        app.update();
        let elapsed = app
            .world()
            .resource::<FrameTimer>()
            .frame_start
            .duration_since(start);
        assert!(
            elapsed >= EARLY_FRAME_MIN_INTERVAL.saturating_sub(Duration::from_millis(1))
                && elapsed < Duration::from_millis(50),
            "a pending wake should start the next frame after about {EARLY_FRAME_MIN_INTERVAL:?}, took {elapsed:?}"
        );
    }

    /// Verifies that the limiter plans each render frame for a tick of the shared grid, which the
    /// frame then starts the render lead ahead of so it finishes before DMX output sends.
    ///
    /// The planned tick is checked rather than the time the frame actually started, which
    /// depends on how promptly the OS resumes the thread.
    #[test]
    fn render_frames_are_planned_for_grid_ticks() {
        let mut app = limited_app(50.0, Duration::ZERO);
        app.update();
        app.update();

        let period = Duration::from_millis(20);
        let timer = app.world().resource::<FrameTimer>();
        let (tick, planned_period) = timer.next_tick.expect("limiter should plan a render");
        assert_eq!(planned_period, period);
        assert!(render_lead(period, timer.render_time) >= MIN_RENDER_LEAD);
        let since_epoch = tick.saturating_duration_since(grid_epoch());
        assert_eq!(
            since_epoch.as_nanos() % period.as_nanos(),
            0,
            "a render frame should be planned for a grid tick"
        );
    }

    /// Verifies that a render lead shrinking from one frame to the next, as it does while the
    /// render time average decays after a slow render, never plans two renders for one tick.
    #[test]
    fn shrinking_render_lead_plans_each_tick_once() {
        let mut app = limited_app(50.0, Duration::ZERO);
        app.update();
        app.world_mut().resource_mut::<FrameTimer>().render_time = Duration::from_millis(4);

        let period = Duration::from_millis(20);
        let mut planned = Vec::new();
        let mut leads = Vec::new();
        for _ in 0..4 {
            app.update();
            let timer = app.world().resource::<FrameTimer>();
            planned.push(timer.next_tick.unwrap().0);
            leads.push(render_lead(period, timer.render_time));
        }
        assert!(
            leads.first() > leads.last(),
            "the render lead should shrink as the render time average decays, got {leads:?}"
        );
        let slots: Vec<Duration> = planned
            .iter()
            .map(|tick| tick.saturating_duration_since(grid_epoch()))
            .collect();
        assert!(
            slots
                .iter()
                .all(|slot| slot.as_nanos() % period.as_nanos() == 0)
                && slots.windows(2).all(|pair| pair[0] < pair[1]),
            "each render should be planned for a later grid tick, got {slots:?}"
        );
    }

    /// Verifies that the render lead follows recent render times within its bounds.
    #[test]
    fn render_lead_tracks_render_time_within_bounds() {
        let period = Duration::from_millis(20);
        assert_eq!(render_lead(period, Duration::ZERO), MIN_RENDER_LEAD);
        assert_eq!(
            render_lead(period, Duration::from_millis(3)),
            Duration::from_millis(7)
        );
        assert_eq!(
            render_lead(period, Duration::from_millis(8)),
            Duration::from_millis(17)
        );
        assert_eq!(
            render_lead(period, Duration::from_millis(30)),
            Duration::from_millis(18)
        );
    }

    /// Verifies that a woken frame only handles input and that the following frame on the grid
    /// renders again.
    #[test]
    fn woken_frames_skip_rendering() {
        let (mut app, waker) = wakeable_app(10.0);
        app.init_resource::<RenderPass>();
        app.update();
        assert!(app.world().resource::<RenderPass>().renders());

        waker.wake();
        app.update();
        assert!(!app.world().resource::<RenderPass>().renders());

        app.update();
        assert!(app.world().resource::<RenderPass>().renders());
    }

    /// Verifies that each render's output instant is the grid tick it was planned for, so
    /// consecutive renders advance playback clocks by whole output periods, and that turning
    /// the limiter off hands renders back to the current time.
    #[test]
    fn render_output_instant_is_the_planned_grid_tick() {
        let period = Duration::from_millis(20);
        let mut app = limited_app(50.0, Duration::ZERO);
        app.init_resource::<RenderPass>();
        app.update();

        let mut output_ticks = Vec::new();
        for _ in 0..4 {
            let planned = app.world().resource::<FrameTimer>().next_tick.unwrap().0;
            app.update();
            let output_at = app.world().resource::<RenderPass>().output_at();
            assert_eq!(
                output_at, planned,
                "a render should be sent on its planned tick"
            );
            output_ticks.push(output_at);
        }
        assert!(
            output_ticks.windows(2).all(|pair| {
                let gap = pair[1] - pair[0];
                gap >= period && gap.as_nanos() % period.as_nanos() == 0
            }),
            "output instants should be whole output periods apart, got {output_ticks:?}"
        );

        let last_tick = *output_ticks.last().unwrap();
        app.world_mut().resource_mut::<FramepaceSettings>().limiter = Limiter::Off;
        app.update();
        let before = Instant::now();
        let output_at = app.world().resource::<RenderPass>().output_at();
        assert!(
            output_at != last_tick && output_at >= before,
            "without a limiter, renders should use the current time, not the last tick"
        );
    }
}
