//! Small thread helpers shared by the hotkey listener and the key recorder.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::sync::atomic::AtomicU32;
#[cfg(windows)]
use std::sync::mpsc::Receiver;

/// A spawned worker thread with its stop message and running flag, shared by the hotkey listener
/// and the key recorder. `running` is cleared by the worker itself right before it exits.
pub struct WorkerThread {
    pub thread_id: u32,
    pub running: Arc<AtomicBool>,
    pub thread: Option<JoinHandle<()>>,
}

impl WorkerThread {
    /// Whether the worker is still alive and has not cleared its running flag.
    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
            && self
                .thread
                .as_ref()
                .is_some_and(|thread| !thread.is_finished())
    }

    /// Posts `stop_message` to the worker's queue when it is still running. A failure is logged
    /// rather than propagated: the caller is already tearing the worker down.
    #[cfg(windows)]
    pub fn request_stop(&self, stop_message: u32, name: &str) {
        if self.is_running()
            && let Err(error) = post_thread_message(self.thread_id, stop_message)
        {
            eprintln!("Could not ask the {name} to stop: {error}");
        }
    }

    /// Joins the worker within `timeout`. Returns `true` when it did not finish in time and was
    /// detached so the UI thread never blocks indefinitely on a stuck worker.
    pub fn join_or_detach(&mut self, timeout: Duration, name: &str) -> bool {
        let timed_out = self
            .thread
            .take()
            .is_some_and(|thread| !join_with_timeout(thread, timeout));
        if timed_out {
            eprintln!("The {name} did not stop within {timeout:?}; detaching it");
        }
        timed_out
    }
}

/// How long stopping a worker thread may wait before the UI gives up and detaches it.
pub const STOP_TIMEOUT: Duration = Duration::from_secs(1);

/// How long starting a worker thread may wait for it to report ready before aborting it.
#[cfg(windows)]
pub const START_TIMEOUT: Duration = Duration::from_secs(1);

/// Waits up to `timeout` for `thread` to finish and joins it when it does. Returns `false` when
/// the thread is still running at the deadline; its handle is then dropped and the thread is
/// detached so the UI thread never blocks indefinitely on a stuck worker.
pub fn join_with_timeout(thread: JoinHandle<()>, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if thread.is_finished() {
            let _ = thread.join();
            return true;
        }
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        thread::sleep((deadline - now).min(Duration::from_millis(2)));
    }
}

/// Posts a plain message to a worker thread's queue without blocking.
#[cfg(windows)]
pub fn post_thread_message(thread_id: u32, message: u32) -> Result<(), String> {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::PostThreadMessageW;

    // SAFETY: posting a plain message to a thread id has no pointer preconditions.
    unsafe { PostThreadMessageW(thread_id, message, WPARAM(0), LPARAM(0)) }
        .map_err(|error| error.to_string())
}

/// Creates the current thread's message queue so posted messages and low-level hook callbacks
/// can be delivered before its message loop starts.
#[cfg(windows)]
pub fn create_thread_queue() -> windows::Win32::UI::WindowsAndMessaging::MSG {
    use windows::Win32::UI::WindowsAndMessaging::{MSG, PM_NOREMOVE, PeekMessageW};

    let mut message = MSG::default();
    // SAFETY: `message` is valid for the call; no window is needed to create a thread queue.
    unsafe {
        let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
    }
    message
}

/// Why [`run_message_loop`] exited.
#[cfg(windows)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageLoopExit {
    /// The caller posted the stop message.
    StopMessage,
    /// `WM_QUIT` or a message retrieval error.
    Quit,
}

/// Pumps the current thread's message queue until `stop_message` arrives or retrieval ends.
/// Other messages are handed to `on_message`.
#[cfg(windows)]
pub fn run_message_loop(
    mut message: windows::Win32::UI::WindowsAndMessaging::MSG,
    stop_message: u32,
    mut on_message: impl FnMut(&windows::Win32::UI::WindowsAndMessaging::MSG),
) -> MessageLoopExit {
    use windows::Win32::UI::WindowsAndMessaging::GetMessageW;

    loop {
        // SAFETY: `message` is a valid MSG and this thread owns its message queue.
        let result = unsafe { GetMessageW(&mut message, None, 0, 0) };
        if result.0 == 0 || result.0 == -1 {
            return MessageLoopExit::Quit;
        }
        if message.message == stop_message {
            return MessageLoopExit::StopMessage;
        }
        on_message(&message);
    }
}

/// Why a worker thread did not report its id before the startup deadline.
#[cfg(windows)]
pub enum StartError {
    /// The worker reported an initialization error.
    Failed(String),
    /// The worker exited without reporting anything.
    Stopped,
    /// The worker missed the deadline and has been asked to stop.
    TimedOut,
}

/// Waits for a newly spawned worker to publish its thread id. On any failure the thread is
/// joined with the same timeout; a timed-out worker is canceled, asked to quit its message loop
/// when its id is already known, and given one last chance to exit. `on_timeout` releases
/// resources the caller owns (such as an installed hook) before the final join.
#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
pub fn await_worker_start(
    thread: JoinHandle<()>,
    ready: Receiver<Result<u32, String>>,
    thread_id: &AtomicU32,
    canceled: &AtomicBool,
    timeout: Duration,
    stop_message: u32,
    worker_name: &str,
    on_timeout: impl FnOnce(),
) -> Result<(u32, JoinHandle<()>), StartError> {
    // Readiness and cleanup share one deadline: callers on the UI thread never wait longer
    // than `timeout` even when the worker hangs after it has been asked to stop.
    let deadline = Instant::now() + timeout;
    match ready.recv_timeout(timeout) {
        Ok(Ok(thread_id)) => Ok((thread_id, thread)),
        Ok(Err(error)) => {
            if !join_with_timeout(thread, deadline.saturating_duration_since(Instant::now())) {
                eprintln!("The {worker_name} did not exit after a failed start; detaching it");
            }
            Err(StartError::Failed(error))
        }
        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
            if !join_with_timeout(thread, deadline.saturating_duration_since(Instant::now())) {
                eprintln!("The {worker_name} did not report ready; detaching it");
            }
            Err(StartError::Stopped)
        }
        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
            // The worker may still publish its id or acquire resources after this point. Ask
            // it to exit and wake its queue when it already has one, then never block the UI
            // waiting for a stuck thread.
            canceled.store(true, Ordering::SeqCst);
            drop(ready);
            let thread_id = thread_id.load(Ordering::SeqCst);
            if thread_id != 0 {
                let _ = post_thread_message(thread_id, stop_message);
            }
            on_timeout();
            if !join_with_timeout(thread, deadline.saturating_duration_since(Instant::now())) {
                eprintln!(
                    "The {worker_name} did not become ready within {timeout:?}; detaching it"
                );
            }
            Err(StartError::TimedOut)
        }
    }
}
#[cfg(test)]
#[path = "threading_tests.rs"]
mod tests;
