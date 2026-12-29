//! Global Start/Stop hotkeys.
//!
//! `RegisterHotKey` attaches a hotkey to the calling *thread's* message queue, not to a window.
//! CPUI's event loop owns the UI thread, so the hotkey lives on a small listener thread that
//! waits on its message queue and wakes the app through a [`Waker`]. A new selection stops the
//! old listener (which unregisters its key) before a new one is created.
//!
//! The service accepts any [`KeyCombo`], so presets and user-recorded combinations go through
//! the same registration path. Passing `None` suspends it while the interface is recording.

use std::sync::Arc;
#[cfg(windows)]
use std::sync::atomic::AtomicU32;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;

use cpui::{Waker, t};

use crate::config::KeyCombo;
use crate::threading::STOP_TIMEOUT;
#[cfg(windows)]
use crate::threading::{MessageLoopExit, START_TIMEOUT, create_thread_queue, run_message_loop};

pub struct HotkeyService {
    requested: Option<KeyCombo>,
    /// The key that was registered before `rebind(None)` suspended global hotkeys for
    /// recording. Remembered so a failed custom registration can still restore the key that
    /// worked before recording started; cleared once any key registers successfully.
    suspended: Option<KeyCombo>,
    active: Option<Active>,
    /// Listeners that did not exit within the stop timeout. Until their `running` flag clears,
    /// they may still own their registration, so the same combination must not be rebound yet.
    stalled: Vec<StalledListener>,
    waker: Waker,
}

struct Active {
    combo: KeyCombo,
    #[cfg(windows)]
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
    /// Cleared by the listener after it unregisters and just before it exits. The flag lets the
    /// UI notice an unexpected exit immediately, without waiting for the OS thread to finish.
    running: Arc<AtomicBool>,
    /// This listener's own queue; replacing the listener also disconnects the old queue so a
    /// detached listener cannot deliver a late press to the new selection.
    presses: Receiver<()>,
}

struct StalledListener {
    combo: KeyCombo,
    running: Arc<AtomicBool>,
}

impl Active {
    /// The listener owns the registration on its own thread and unregisters it before leaving.
    /// A finished thread therefore means the key is no longer registered.
    fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
            && self
                .thread
                .as_ref()
                .is_some_and(|thread| !thread.is_finished())
    }
}

impl HotkeyService {
    pub fn new(waker: Waker) -> Self {
        Self {
            requested: None,
            suspended: None,
            active: None,
            stalled: Vec::new(),
            waker,
        }
    }

    /// Makes `combo` the active global hotkey, or suspends global hotkeys when it is `None`.
    /// Rebinding is synchronous so an error can be shown immediately, and so the previous key is
    /// unregistered before the new one is tried. If the new key cannot be registered, the
    /// previously requested key is restored when possible.
    pub fn rebind(&mut self, combo: Option<KeyCombo>) -> Result<(), String> {
        // A listener can end without anyone asking it to (a message-loop error, for example).
        // Forget such a registration before the equality check below would mistake it for live.
        self.forget_finished_listener();
        self.prune_stalled();
        if self.requested == combo && (combo.is_none() || self.active.is_some()) {
            return Ok(());
        }
        // Refuse a combination that a detached listener may still own before tearing down the
        // key that is currently working. The working listener must survive a rejected rebind.
        if let Some(combo) = combo
            && self.is_stalled(combo)
        {
            // Nothing is registered right now (for example after recording suspended the
            // previous key). Restore that suspended key so a rejected selection does not leave
            // the service without its working fallback.
            if self.active.is_none() {
                self.restore_fallback(self.suspended, combo);
            }
            return Err(t!("error-hotkey-listener-stuck", combo = combo.to_string()).to_string());
        }

        let previous = self.requested;
        self.stop_active();
        self.requested = None;
        // While recording, `requested` is `None`, so remember the key that was active before
        // suspension as the fallback for a failed custom registration.
        let fallback = previous.or(self.suspended);

        let Some(combo) = combo else {
            if let Some(previous) = previous {
                self.suspended = Some(previous);
            }
            return Ok(());
        };

        #[cfg(windows)]
        {
            match spawn_listener(combo, self.waker.clone()) {
                Ok(active) => {
                    self.active = Some(active);
                    self.requested = Some(combo);
                    self.suspended = None;
                    Ok(())
                }
                Err(error) => {
                    self.restore_fallback(fallback, combo);
                    Err(error)
                }
            }
        }

        #[cfg(not(windows))]
        {
            let _ = (combo, fallback);
            Err(t!("error-hotkeys-windows-only").to_string())
        }
    }

    /// Tries to restore `fallback` after registering `attempted` failed. A fallback that is
    /// itself still owned by a detached listener is left alone.
    fn restore_fallback(&mut self, fallback: Option<KeyCombo>, attempted: KeyCombo) {
        let Some(fallback) = fallback else {
            return;
        };
        if fallback == attempted || self.is_stalled(fallback) {
            return;
        }
        #[cfg(windows)]
        if let Ok(active) = spawn_listener(fallback, self.waker.clone()) {
            self.active = Some(active);
            self.requested = Some(fallback);
            self.suspended = None;
        }
        #[cfg(not(windows))]
        let _ = fallback;
    }

    fn prune_stalled(&mut self) {
        self.stalled
            .retain(|stalled| stalled.running.load(Ordering::Acquire));
    }

    fn is_stalled(&self, combo: KeyCombo) -> bool {
        self.stalled
            .iter()
            .any(|stalled| stalled.running.load(Ordering::Acquire) && stalled.combo == combo)
    }

    /// Whether a key is currently registered with Windows. Used by the UI to decide whether a
    /// failed rebind was automatically rolled back or still needs to be tried again.
    pub fn has_active(&self) -> bool {
        self.active.as_ref().is_some_and(Active::is_running)
    }

    /// The combination currently registered with Windows, if any. When a rebind fails after a
    /// recording was suspended, this is the key the service restored, which can differ from the
    /// selection the form tried to register.
    pub fn active_combo(&self) -> Option<KeyCombo> {
        self.has_active().then_some(self.requested).flatten()
    }

    /// Drops the handle of a listener that ended on its own. It unregisters its key before
    /// leaving, so nothing is active until a new listener is started.
    fn forget_finished_listener(&mut self) {
        if self
            .active
            .as_ref()
            .is_some_and(|active| !active.is_running())
        {
            self.active = None;
            self.requested = None;
        }
    }

    /// Returns how many hotkey presses arrived on the active listener since the previous call.
    /// Called from the UI thread.
    pub fn take_press_count(&self) -> usize {
        self.active
            .as_ref()
            .map_or(0, |active| active.presses.try_iter().count())
    }

    fn stop_active(&mut self) {
        if let Some(mut active) = self.active.take() {
            #[cfg(windows)]
            if active.is_running()
                && let Err(error) =
                    crate::threading::post_thread_message(active.thread_id, STOP_MESSAGE)
            {
                eprintln!("Could not ask the hotkey listener to stop: {error}");
            }
            let timed_out = active
                .thread
                .take()
                .is_some_and(|thread| !crate::threading::join_with_timeout(thread, STOP_TIMEOUT));
            if timed_out {
                // Never block the UI forever on a listener that failed to shut down; it is
                // detached and will unregister its key whenever it finally exits. Remember its
                // combination while it may still own the registration so it is not rebound.
                eprintln!("The hotkey listener did not stop within {STOP_TIMEOUT:?}; detaching it");
                if active.running.load(Ordering::Acquire) {
                    self.stalled.push(StalledListener {
                        combo: active.combo,
                        running: Arc::clone(&active.running),
                    });
                }
            }
            // Dropping `active` closes its press queue, so presses already queued by the old
            // listener cannot toggle a job after the selection changed, and a detached listener
            // can no longer deliver presses to the new active queue.
        }
    }
}

impl Drop for HotkeyService {
    fn drop(&mut self) {
        self.stop_active();
    }
}

#[cfg(windows)]
const HOTKEY_ID: i32 = 0x233;

#[cfg(windows)]
const STOP_MESSAGE: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 1;

/// Releases the registration on every exit from the listener thread, including panics, and
/// clears the shared running flag so a stuck entry can never outlive its registration.
#[cfg(windows)]
struct ListenerGuard {
    running: Arc<AtomicBool>,
    waker: Waker,
    notify: bool,
    registered: bool,
}

#[cfg(windows)]
impl Drop for ListenerGuard {
    fn drop(&mut self) {
        if self.registered {
            use windows::Win32::UI::Input::KeyboardAndMouse::UnregisterHotKey;

            // SAFETY: the guard is dropped on the listener thread that registered the key.
            unsafe {
                let _ = UnregisterHotKey(None, HOTKEY_ID);
            }
        }
        self.running.store(false, Ordering::Release);
        if self.notify {
            self.waker.wake();
        }
    }
}

#[cfg(windows)]
fn spawn_listener(combo: KeyCombo, waker: Waker) -> Result<Active, String> {
    let (ready_sender, ready) = mpsc::channel::<Result<u32, String>>();
    let (press_sender, presses) = mpsc::channel();
    let running = Arc::new(AtomicBool::new(true));
    let listener_running = Arc::clone(&running);
    let started_thread_id = Arc::new(AtomicU32::new(0));
    let listener_thread_id = Arc::clone(&started_thread_id);
    let canceled = Arc::new(AtomicBool::new(false));
    let listener_canceled = Arc::clone(&canceled);

    let thread = std::thread::Builder::new()
        .name("auto-mouse-hotkey".to_owned())
        .spawn(move || {
            listener(
                combo,
                waker,
                press_sender,
                ready_sender,
                listener_running,
                listener_thread_id,
                listener_canceled,
            )
        })
        .map_err(|error| t!("error-start-hotkey-thread", detail = error.to_string()).to_string())?;

    let (thread_id, thread) = crate::threading::await_worker_start(
        thread,
        ready,
        &started_thread_id,
        &canceled,
        START_TIMEOUT,
        STOP_MESSAGE,
        "hotkey listener",
        || {},
    )
    .map_err(|error| match error {
        crate::threading::StartError::Failed(error) => error,
        crate::threading::StartError::Stopped => t!("error-hotkey-thread-stopped").to_string(),
        crate::threading::StartError::TimedOut => t!("error-hotkey-start-timeout").to_string(),
    })?;
    Ok(Active {
        combo,
        thread_id,
        thread: Some(thread),
        running,
        presses,
    })
}

#[cfg(windows)]
fn listener(
    combo: KeyCombo,
    waker: Waker,
    press_sender: Sender<()>,
    ready: Sender<Result<u32, String>>,
    running: Arc<AtomicBool>,
    started_thread_id: Arc<AtomicU32>,
    canceled: Arc<AtomicBool>,
) {
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey,
    };
    use windows::Win32::UI::WindowsAndMessaging::WM_HOTKEY;

    // MOD_NOREPEAT prevents one held key or held combination from toggling repeatedly.
    let mut modifiers = MOD_NOREPEAT;
    if combo.ctrl {
        modifiers |= MOD_CONTROL;
    }
    if combo.alt {
        modifiers |= MOD_ALT;
    }
    if combo.shift {
        modifiers |= MOD_SHIFT;
    }
    let modifiers: HOT_KEY_MODIFIERS = modifiers;

    // Create this thread's message queue before reporting the thread id, so the UI thread can
    // always post STOP_MESSAGE even if registration fails a moment later.
    let message = create_thread_queue();

    let mut guard = ListenerGuard {
        running,
        waker: waker.clone(),
        notify: true,
        registered: false,
    };
    // SAFETY: GetCurrentThreadId has no preconditions.
    let thread_id = unsafe { GetCurrentThreadId() };
    started_thread_id.store(thread_id, Ordering::SeqCst);
    if canceled.load(Ordering::SeqCst) {
        guard.notify = false;
        return;
    }
    let registered =
        unsafe { RegisterHotKey(None, HOTKEY_ID, modifiers, u32::from(combo.virtual_key)) };
    if let Err(error) = registered {
        guard.notify = false;
        let _ = ready.send(Err(t!(
            "error-hotkey-register",
            combo = combo.to_string(),
            detail = error.to_string()
        )
        .to_string()));
        return;
    }
    guard.registered = true;

    if ready.send(Ok(thread_id)).is_err() {
        // The caller gave up waiting for this listener. Drop the guard to unregister the key.
        guard.notify = false;
        return;
    }

    let exit = run_message_loop(message, STOP_MESSAGE, |message| {
        if message.message == WM_HOTKEY && message.wParam.0 == HOTKEY_ID as usize {
            let _ = press_sender.send(());
            waker.wake();
        }
    });
    if exit == MessageLoopExit::StopMessage {
        guard.notify = false;
    }

    // Dropping the guard unregisters on this thread, clears the running flag and, for an
    // unexpected exit, wakes the UI so it can re-register the hotkey.
}
#[cfg(test)]
#[path = "hotkey_tests.rs"]
mod tests;
