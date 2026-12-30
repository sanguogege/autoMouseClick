//! The clicking engine, kept separate from the immediate-mode interface.
//!
//! A click job runs on its own thread so the UI can still draw and respond to Stop while a
//! long job is in progress. Cancellation is a dropped channel: the worker blocks in
//! `recv_timeout`, so the wait between clicks wakes up at once.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use cpui::{Waker, t};

use crate::config::{ClickConfig, ScriptMode};
use crate::mouse_input::{self, MouseButton, WHEEL_DELTA};
use crate::script::{ButtonState, Node, Script, Step};

/// Windows' 0.8–1.2 interval multiplier for Random jitter.
const JITTER_MIN: f64 = 0.8;
const JITTER_SPAN: f64 = 0.4;

/// A snapshot of everything a worker needs. Changing the controls after Start does not alter
/// the job that is already running.
#[derive(Debug)]
pub struct ClickTask {
    pub mode: ScriptMode,
    pub interval: Duration,
    pub count: u32,
    pub random_jitter: bool,
    /// Present only for [`ScriptMode::Custom`]. The script is loaded and parsed before the
    /// worker starts, so a bad file cannot leave a half-finished job behind.
    pub script: Option<Script>,
}

impl ClickTask {
    /// Snapshots the form. For Custom scripts this also loads and validates the chosen file, so
    /// changing the form or the file afterwards cannot affect the job that is about to run.
    pub fn from_config(config: &ClickConfig) -> Result<Self, String> {
        let script = if config.script_mode == ScriptMode::Custom {
            let path = config.script_file.trim();
            if path.is_empty() {
                return Err(t!("error-script-file-first").to_string());
            }
            Some(Script::load(path)?)
        } else {
            None
        };

        let task = Self {
            mode: config.script_mode,
            interval: Duration::from_millis(u64::from(config.interval)),
            count: config.click_count,
            random_jitter: config.random_jitter,
            script,
        };
        task.validate()?;
        Ok(task)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.mode.uses_timing() {
            if self.interval.is_zero() {
                return Err(t!("error-interval-positive").to_string());
            }
            if self.count == 0 {
                return Err(t!("error-count-positive").to_string());
            }
            return Ok(());
        }
        match self.mode {
            ScriptMode::LeftHold | ScriptMode::RightHold => Ok(()),
            ScriptMode::Custom => {
                let script = self
                    .script
                    .as_ref()
                    .ok_or_else(|| t!("error-script-not-loaded").to_string())?;
                script.validate_input_state()
            }
            ScriptMode::LeftClick
            | ScriptMode::RightClick
            | ScriptMode::ScrollUp
            | ScriptMode::ScrollDown => unreachable!("timing modes handled above"),
        }
    }
}

/// What a finished worker tells the interface thread.
#[derive(Debug, PartialEq, Eq)]
pub struct JobReport {
    /// The mode the job ran in; the interface uses it to word its completion notice correctly.
    pub mode: ScriptMode,
    /// Successful units of work: clicks/notches for built-in modes, executed script commands
    /// (including waits and moves) for Custom.
    pub completed: u64,
    pub cancelled: bool,
    pub error: Option<String>,
    /// Whether a hold-mode job actually pressed the mouse button. A hold stopped before it
    /// pressed anything must not claim release.
    pub hold_pressed: bool,
}

impl JobReport {
    fn new(mode: ScriptMode, completed: u64) -> Self {
        Self {
            mode,
            completed,
            cancelled: false,
            error: None,
            hold_pressed: false,
        }
    }

    fn finished(mode: ScriptMode, completed: u64) -> Self {
        Self::new(mode, completed)
    }

    fn cancelled(mode: ScriptMode, completed: u64) -> Self {
        Self {
            cancelled: true,
            ..Self::new(mode, completed)
        }
    }

    fn failed(mode: ScriptMode, completed: u64, error: impl Into<String>) -> Self {
        Self {
            error: Some(error.into()),
            ..Self::new(mode, completed)
        }
    }
}

struct Job {
    mode: ScriptMode,
    /// Dropping this sender turns the worker's `recv_timeout` into a cancellation. It also
    /// wakes a worker sleeping on the next click.
    cancel: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

/// Owns at most one click job. It lives on the UI thread; the worker is behind a channel and
/// a wake callback.
pub struct Automation {
    job: Option<Job>,
    events: Receiver<JobReport>,
    event_sender: Sender<JobReport>,
}

impl Default for Automation {
    fn default() -> Self {
        Self::new()
    }
}

/// Drains the report channel, keeping the newest report (only one job runs at a time).
fn latest_report(events: &Receiver<JobReport>) -> Option<JobReport> {
    let mut latest = None;
    while let Ok(report) = events.try_recv() {
        latest = Some(report);
    }
    latest
}

impl Automation {
    pub fn new() -> Self {
        let (event_sender, events) = mpsc::channel();
        Self {
            job: None,
            events,
            event_sender,
        }
    }

    pub fn is_active(&self) -> bool {
        self.job.is_some()
    }

    /// Whether the current worker thread has exited. Its report was sent before that happened,
    /// so a finished thread also means the completion report is already waiting to be collected.
    #[cfg(test)]
    pub(crate) fn worker_finished(&self) -> bool {
        self.job
            .as_ref()
            .and_then(|job| job.thread.as_ref())
            .is_some_and(JoinHandle::is_finished)
    }

    /// Starts a job.
    pub fn start(&mut self, config: &ClickConfig, waker: Waker) -> Result<(), String> {
        if self.job.is_some() {
            return Err(t!("error-job-running").to_string());
        }

        let task = ClickTask::from_config(config)?;
        let mode = task.mode;

        let (cancel, cancel_rx) = mpsc::channel::<()>();
        let events = self.event_sender.clone();
        let worker_waker = waker.clone();
        let thread = thread::Builder::new()
            .name("auto-mouse-click".to_owned())
            .spawn(move || {
                let report = execute(task, &cancel_rx);
                // If the interface was dropped, there is nobody left to notify.
                let _ = events.send(report);
                worker_waker.wake();
            })
            .map_err(|error| {
                t!("error-start-click-thread", detail = error.to_string()).to_string()
            })?;

        self.job = Some(Job {
            mode,
            cancel: Some(cancel),
            thread: Some(thread),
        });
        // The button was drawn before it was clicked; wake once so it is redrawn as Stop.
        waker.wake();
        Ok(())
    }

    /// Asks the worker to stop. The job stays active until its final report is collected, so a
    /// second Start cannot overlap a worker that is still releasing a held button.
    pub fn stop(&mut self) {
        if let Some(job) = self.job.as_mut() {
            job.cancel.take();
        }
    }

    /// Collects a finished worker, if there is one, and joins its thread. Call this in
    /// `App::update`, which is where the worker's waker brings us.
    pub fn poll(&mut self) -> Option<JobReport> {
        let mut report = latest_report(&self.events);

        // A worker that panicked or otherwise exited without sending a report must not leave
        // the app stuck in the "running" state. The normal report is sent before the thread
        // finishes, so checking the channel again after seeing a finished thread avoids a race.
        if report.is_none()
            && let Some(job) = self.job.as_ref()
            && job.thread.as_ref().is_some_and(JoinHandle::is_finished)
        {
            report = Some(self.events.try_recv().ok().unwrap_or_else(|| {
                JobReport::failed(job.mode, 0, t!("error-worker-stopped").to_string())
            }));
        }

        report.as_ref()?;
        self.finish_job();
        report
    }

    /// Cancels an active job, waits for its worker to finish, and returns its final report.
    /// Used at application shutdown so a running job is stopped cleanly.
    pub fn shutdown(&mut self) -> Option<JobReport> {
        let mut report = latest_report(&self.events);
        if let Some(mut job) = self.job.take() {
            let mode = job.mode;
            drop(job.cancel.take());
            if let Some(thread) = job.thread.take() {
                let _ = thread.join();
            }
            // A report collected before joining must not be replaced: the job may have
            // finished and sent it before shutdown ran, with the UI simply not having polled
            // yet. Only fall back to a failure when no report arrived at all.
            if let Some(final_report) = latest_report(&self.events) {
                report = Some(final_report);
            } else if report.is_none() {
                report = Some(JobReport::failed(
                    mode,
                    0,
                    t!("error-worker-stopped").to_string(),
                ));
            }
        }
        report
    }

    fn finish_job(&mut self) {
        if let Some(mut job) = self.job.take() {
            drop(job.cancel.take());
            if let Some(thread) = job.thread.take() {
                let _ = thread.join();
            }
        }
    }
}

impl Drop for Automation {
    fn drop(&mut self) {
        // Dropping the sender cancels, and joining gives a held button time to be released.
        let _ = self.shutdown();
    }
}

/// The side effects of a job. Production uses [`SystemBackend`]; tests substitute a fake so
/// cancellation and failure paths can be checked without injecting real input.
trait Backend {
    fn press(&self, button: MouseButton) -> Result<(), String>;
    fn release(&self, button: MouseButton) -> Result<(), String>;
    fn wheel(&self, delta: i32) -> Result<(), String>;
    fn move_to(&self, x: i32, y: i32) -> Result<(), String>;
}

struct SystemBackend;

impl Backend for SystemBackend {
    fn press(&self, button: MouseButton) -> Result<(), String> {
        mouse_input::press(button)
    }

    fn release(&self, button: MouseButton) -> Result<(), String> {
        mouse_input::release(button)
    }

    fn wheel(&self, delta: i32) -> Result<(), String> {
        mouse_input::wheel(delta)
    }

    fn move_to(&self, x: i32, y: i32) -> Result<(), String> {
        mouse_input::move_to(x, y)
    }
}

fn execute(task: ClickTask, cancel: &Receiver<()>) -> JobReport {
    execute_with(&SystemBackend, task, cancel)
}

fn execute_with(backend: &dyn Backend, task: ClickTask, cancel: &Receiver<()>) -> JobReport {
    let mode = task.mode;
    if is_cancelled(cancel) {
        return JobReport::cancelled(mode, 0);
    }

    match mode {
        ScriptMode::LeftClick => {
            run_repeated(backend, Repeat::Click(MouseButton::Left), &task, cancel)
        }
        ScriptMode::RightClick => {
            run_repeated(backend, Repeat::Click(MouseButton::Right), &task, cancel)
        }
        ScriptMode::ScrollUp => run_repeated(backend, Repeat::Wheel(WHEEL_DELTA), &task, cancel),
        ScriptMode::ScrollDown => run_repeated(backend, Repeat::Wheel(-WHEEL_DELTA), &task, cancel),
        ScriptMode::LeftHold => run_hold(backend, mode, MouseButton::Left, cancel),
        ScriptMode::RightHold => run_hold(backend, mode, MouseButton::Right, cancel),
        ScriptMode::Custom => match task.script.as_ref() {
            Some(script) => run_script(backend, script, cancel),
            None => JobReport::failed(mode, 0, t!("error-script-not-loaded").to_string()),
        },
    }
}

enum Repeat {
    Click(MouseButton),
    Wheel(i32),
}

impl Repeat {
    fn send(&self, backend: &dyn Backend, held: &mut HeldInput<'_>) -> Result<(), String> {
        match self {
            Self::Click(button) => held.click_button(*button),
            Self::Wheel(delta) => backend.wheel(*delta),
        }
    }
}

/// Normal clicks and wheel ticks: inject one event, then wait a (possibly jittered) interval.
/// A long press is not here: it holds until the user stops the job.
fn run_repeated(
    backend: &dyn Backend,
    action: Repeat,
    task: &ClickTask,
    cancel: &Receiver<()>,
) -> JobReport {
    let mut rng = Rng::new();
    let mut completed = 0;
    let mut held = HeldInput::new(backend);

    for index in 0..task.count {
        if is_cancelled(cancel) {
            return JobReport::cancelled(task.mode, completed);
        }
        if let Err(error) = action.send(backend, &mut held) {
            let error = merge_release_error(error, held.release_all());
            return JobReport::failed(task.mode, completed, error);
        }
        completed += 1;

        // There is nothing left to wait for after the last click.
        if index + 1 < task.count {
            let delay = task.next_delay(&mut rng);
            if !wait_for(cancel, delay) || is_cancelled(cancel) {
                return JobReport::cancelled(task.mode, completed);
            }
        }
    }

    if let Some(error) = held.release_all() {
        return JobReport::failed(task.mode, completed, error);
    }
    JobReport::finished(task.mode, completed)
}

/// Press and hold until stopped, then always release. Like the original tool, a long press runs
/// until Stop is pressed; the click count and interval do not apply to this mode.
fn run_hold(
    backend: &dyn Backend,
    mode: ScriptMode,
    button: MouseButton,
    cancel: &Receiver<()>,
) -> JobReport {
    if is_cancelled(cancel) {
        return JobReport::cancelled(mode, 0);
    }

    let mut held = HeldInput::new(backend);
    if let Err(error) = held.press_button(button) {
        return JobReport::failed(mode, 0, error);
    }

    // The controller cancels by dropping the sender; no value is ever sent on this channel.
    let _ = cancel.recv();

    match held.release_button(button) {
        Ok(()) => {
            let mut report = JobReport::cancelled(mode, 0);
            report.hold_pressed = true;
            report
        }
        Err(error) => {
            let error = held.release_all().unwrap_or(error);
            let mut report = JobReport::cancelled(mode, 0);
            report.error = Some(t!("error-release-button", detail = error).to_string());
            report.hold_pressed = true;
            report
        }
    }
}

/// Runs a parsed custom script once, from top to bottom. Every script is self-timed through
/// its `delay` and `repeat` commands, so the form's interval, count and jitter are not used.
/// Cancellation is checked before every command and while waiting, which also covers loops
/// made only of instant actions such as clicks and moves.
fn run_script(backend: &dyn Backend, script: &Script, cancel: &Receiver<()>) -> JobReport {
    let mut held = HeldInput::new(backend);
    let mut completed = 0u64;
    let mode = ScriptMode::Custom;
    let outcome = run_steps(script.steps(), backend, cancel, &mut held, &mut completed);

    let unfinished_buttons = held.any_button();
    let release_errors = held.release_all();
    match outcome {
        Ok(()) => {
            if let Some(error) = combine_errors(FailureKind::Finished, release_errors) {
                return JobReport::failed(mode, completed, error);
            }
            if unfinished_buttons {
                return JobReport::failed(
                    mode,
                    completed,
                    t!("error-script-ends-held").to_string(),
                );
            }
            JobReport::finished(mode, completed)
        }
        Err(ScriptStop::Cancelled) => {
            let mut report = JobReport::cancelled(mode, completed);
            report.error = combine_errors(FailureKind::Stopped, release_errors);
            report
        }
        Err(ScriptStop::Failed(error)) => {
            let error =
                combine_errors(FailureKind::Failed(&error), release_errors).unwrap_or(error);
            JobReport::failed(mode, completed, error)
        }
    }
}

enum FailureKind<'a> {
    Finished,
    Stopped,
    Failed(&'a str),
}

/// Renders the release error for a script outcome: a normal finish reports release says
/// nothing about stopping, a cancellation mentions Stop, and a primary failure keeps its own
/// message with any release failure appended.
fn combine_errors(kind: FailureKind<'_>, error: Option<String>) -> Option<String> {
    let detail = error?;
    match kind {
        FailureKind::Finished => Some(t!("error-release-held-button", detail = detail).to_string()),
        FailureKind::Stopped => {
            Some(t!("error-release-held-after-stop", detail = detail).to_string())
        }
        FailureKind::Failed(error) => Some(merge_release_error(error.to_owned(), Some(detail))),
    }
}

fn merge_release_error(error: String, release_error: Option<String>) -> String {
    match release_error {
        Some(release_error) => t!(
            "error-release-held-also",
            error = error,
            release_error = release_error
        )
        .to_string(),
        None => error,
    }
}

enum ScriptStop {
    Cancelled,
    Failed(String),
}

fn run_steps(
    steps: &[Node],
    backend: &dyn Backend,
    cancel: &Receiver<()>,
    held: &mut HeldInput<'_>,
    completed: &mut u64,
) -> Result<(), ScriptStop> {
    for node in steps {
        if is_cancelled(cancel) {
            return Err(ScriptStop::Cancelled);
        }

        match &node.step {
            Step::Delay(duration) => {
                if !wait_for(cancel, *duration) || is_cancelled(cancel) {
                    return Err(ScriptStop::Cancelled);
                }
            }
            Step::MoveTo { x, y } => {
                backend.move_to(*x, *y).map_err(ScriptStop::Failed)?;
            }
            Step::Click(button) => {
                // A click presses and releases with state tracking. It would silently release a
                // button held by an earlier *_down command without updating that state, so the
                // shared button-state rules reject the mix before the first half of the click.
                held.click_button(*button).map_err(ScriptStop::Failed)?;
            }
            Step::Press(button) => {
                held.press_button(*button).map_err(ScriptStop::Failed)?;
            }
            Step::Release(button) => {
                held.release_button(*button).map_err(ScriptStop::Failed)?;
            }
            Step::Scroll { up, notches } => {
                let notches = i32::try_from(*notches)
                    .map_err(|_| ScriptStop::Failed(t!("error-scroll-too-large").to_string()))?;
                let delta = notches
                    .checked_mul(WHEEL_DELTA)
                    .ok_or_else(|| ScriptStop::Failed(t!("error-scroll-too-large").to_string()))?;
                let delta = if *up { delta } else { -delta };
                backend.wheel(delta).map_err(ScriptStop::Failed)?;
            }
            Step::Repeat { times, body } => {
                for _ in 0..*times {
                    if is_cancelled(cancel) {
                        return Err(ScriptStop::Cancelled);
                    }
                    run_steps(body, backend, cancel, held, completed)?;
                }
                // A repeat block is structure, not a unit of work; its body updates the count.
                continue;
            }
        }
        *completed += 1;
    }
    Ok(())
}

fn is_cancelled(cancel: &Receiver<()>) -> bool {
    match cancel.try_recv() {
        Ok(()) | Err(mpsc::TryRecvError::Disconnected) => true,
        Err(mpsc::TryRecvError::Empty) => false,
    }
}

/// Tracks buttons pressed by clicks or `*_down` so every exit path (normal end, cancellation or
/// an input error) releases them. A click presses and then releases as two calls; if the release
/// fails, the flag stays set and the cleanup paths retry the release. Methods only change state
/// after the corresponding call succeeds; `Drop` is the final safety net if the worker thread
/// unwinds.
struct HeldInput<'a> {
    backend: &'a dyn Backend,
    buttons: ButtonState,
    /// Set once an explicit cleanup has run so `Drop` does not silently retry a release whose
    /// final failure was already reported to the user.
    finalized: bool,
}

impl<'a> HeldInput<'a> {
    fn new(backend: &'a dyn Backend) -> Self {
        Self {
            backend,
            buttons: ButtonState::default(),
            finalized: false,
        }
    }

    fn any_button(&self) -> bool {
        self.buttons.any()
    }

    fn press_button(&mut self, button: MouseButton) -> Result<(), String> {
        let next = self.buttons.after_press(button)?;
        self.backend.press(button)?;
        self.buttons = next;
        self.finalized = false;
        Ok(())
    }

    fn release_button(&mut self, button: MouseButton) -> Result<(), String> {
        let next = self.buttons.after_release(button)?;
        self.backend.release(button)?;
        self.buttons = next;
        Ok(())
    }

    /// A complete click as separate press and release calls, tracked across partial failure.
    fn click_button(&mut self, button: MouseButton) -> Result<(), String> {
        self.buttons.check_click(button)?;
        self.press_button(button)?;
        self.release_button(button)
    }

    /// Releases any still held button, with one retry when a release fails. Every held button
    /// is attempted even when one call fails, so a failure on one does not keep the other down.
    /// Flags stay set on failure for the retry.
    fn release_all(&mut self) -> Option<String> {
        self.finalized = true;
        match self.release_buttons_once() {
            None => None,
            Some(_) => self.release_buttons_once(),
        }
    }

    fn release_buttons_once(&mut self) -> Option<String> {
        let mut first_error = None;
        for button in [MouseButton::Left, MouseButton::Right] {
            if !self.buttons.is_held(button) {
                continue;
            }
            match self.backend.release(button) {
                Ok(()) => {
                    // Release succeeded, so dropping the held flag is infallible.
                    if let Ok(next) = self.buttons.after_release(button) {
                        self.buttons = next;
                    }
                }
                Err(error) => {
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                }
            }
        }
        first_error
    }
}

impl Drop for HeldInput<'_> {
    fn drop(&mut self) {
        if !self.finalized {
            let _ = self.release_buttons_once();
        }
    }
}

impl ClickTask {
    fn next_delay(&self, rng: &mut Rng) -> Duration {
        if !self.random_jitter {
            return self.interval;
        }
        let factor = JITTER_MIN + rng.unit() * JITTER_SPAN;
        let millis = (self.interval.as_secs_f64() * 1000.0 * factor).round() as u64;
        Duration::from_millis(millis)
    }
}

/// Waits until `duration` has elapsed. Returns `true` on timeout and `false` when cancelled.
fn wait_for(cancel: &Receiver<()>, duration: Duration) -> bool {
    if is_cancelled(cancel) {
        return false;
    }
    if duration.is_zero() {
        return true;
    }

    // Wake periodically when the wait is too long for a single platform timer, so Stop still
    // works without ever overflowing it.
    let deadline = Instant::now().checked_add(duration);
    loop {
        let wait = match deadline {
            Some(deadline) => {
                let now = Instant::now();
                if now >= deadline {
                    return true;
                }
                deadline.saturating_duration_since(now)
            }
            None => Duration::from_secs(3600),
        };
        match cancel.recv_timeout(wait) {
            // `Ok` is not used by Automation::stop (it drops the sender), but treating it as
            // cancellation keeps the helper correct for any future caller.
            Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => return false,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
        }
    }
}

/// Small, seedable xorshift generator: enough for an interval jitter and no extra dependency.
struct Rng(u64);

impl Rng {
    fn new() -> Self {
        static SEQUENCE: AtomicU64 = AtomicU64::new(0x9E37_79B9_7F4A_7C15);
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_nanos() as u64)
            .unwrap_or(0);
        let seed = time ^ SEQUENCE.fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed);
        Self(if seed == 0 {
            0xD1B5_4A32_D192_ED03
        } else {
            seed
        })
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Uniform in [0, 1).
    fn unit(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }
}

#[cfg(test)]
#[path = "clicker_tests.rs"]
mod tests;
