//! Captures a custom global-hotkey combination from keyboard input.
//!
//! On Windows, Winit/CPUI can fail to deliver keys pressed with Ctrl+Alt together (the pair is
//! treated like AltGr by the Windows keyboard stack), so those combinations never reach CPUI's
//! `Input::shortcuts`. While recording, a tiny capture thread therefore installs a low-level
//! keyboard hook (`WH_KEYBOARD_LL`) and reads every main-key press with its modifier state.
//! A hook is used instead of polling `GetAsyncKeyState` so quick taps and a modifier released
//! right after the main key cannot slip between two polls. CPUI's per-frame shortcuts remain as a
//! fallback for input paths the hook cannot see (for example synthetic window messages).
//!
//! Pure modifier presses keep the recorder waiting for a main key. Escape or losing window
//! focus cancels and restores the previous hotkey; the caller removes the old global registration
//! while recording is active. A recorded combination needs Ctrl or Alt plus a supported main key,
//! so Shift-only combinations cannot capture ordinary typing.

#[cfg(windows)]
use std::cell::RefCell;
#[cfg(windows)]
use std::collections::HashSet;
#[cfg(windows)]
use std::sync::Arc;
#[cfg(windows)]
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};

use cpui::{Input, Key, KeyCode, Waker, t};

use crate::config::{Hotkey, KeyCombo, is_supported_hotkey_key, named_key_virtual_key};
use crate::threading::STOP_TIMEOUT;
#[cfg(windows)]
use crate::threading::{MessageLoopExit, START_TIMEOUT, create_thread_queue, run_message_loop};

/// A hint for the status line while recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RecorderHint {
    #[default]
    None,
    NeedsModifier,
    UnsupportedKey,
}

/// Result of handling one frame's keyboard input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordEvent {
    /// Still waiting for a supported main key.
    None,
    /// A main key was pressed without Ctrl or Alt; recording continues.
    NeedsModifier,
    /// The key has no supported Windows virtual-key mapping in the active layout; recording
    /// continues.
    UnsupportedKey,
    /// Escape was pressed. Contains the hotkey that was selected before recording began.
    Cancelled(Hotkey),
    /// The Windows capture thread stopped unexpectedly. Contains the hotkey selected before
    /// recording began and a user-facing error.
    Interrupted(Hotkey, String),
    /// A complete combination was captured.
    Recorded(KeyCombo),
}

/// A real key transition reported by the Windows keyboard hook.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RawKeyEvent {
    virtual_key: u16,
    ctrl: bool,
    alt: bool,
    shift: bool,
}

struct CaptureThread {
    #[cfg(windows)]
    thread_id: u32,
    #[cfg(windows)]
    running: Arc<AtomicBool>,
    /// Shared with the hook callback; clearing it immediately stops the hook from recording or
    /// swallowing keys, even if the capture thread cannot be joined and is left detached.
    #[cfg(windows)]
    capturing: Arc<AtomicBool>,
    /// The installed hook handle, shared with the capture thread so a timed-out capture thread
    /// can still be unhooked immediately from the UI thread.
    #[cfg(windows)]
    hook: Arc<AtomicUsize>,
    thread: Option<JoinHandle<()>>,
}

impl CaptureThread {
    #[cfg(windows)]
    fn is_running(&self) -> bool {
        self.running.load(Ordering::Acquire)
            && self
                .thread
                .as_ref()
                .is_some_and(|thread| !thread.is_finished())
    }

    fn stop(mut self) {
        #[cfg(windows)]
        {
            self.capturing.store(false, Ordering::Release);
        }
        #[cfg(windows)]
        if self.is_running()
            && let Err(error) =
                crate::threading::post_thread_message(self.thread_id, RECORDER_STOP_MESSAGE)
        {
            eprintln!("Could not ask the key recorder to stop: {error}");
        }
        if let Some(thread) = self.thread.take()
            && !crate::threading::join_with_timeout(thread, STOP_TIMEOUT)
        {
            // Never block the UI forever on a capture thread that failed to shut down; it is
            // detached and the hook is removed here instead of waiting for that thread to exit.
            eprintln!("The key recorder did not stop within {STOP_TIMEOUT:?}; detaching it");
            #[cfg(windows)]
            unhook_installed(&self.hook);
        }
    }
}

#[derive(Default)]
pub struct HotkeyRecorder {
    /// `Some(previous)` exactly while recording. `previous` is restored when Escape cancels.
    previous: Option<Hotkey>,
    hint: RecorderHint,
    key_events: Option<Receiver<RawKeyEvent>>,
    capture: Option<CaptureThread>,
}

impl Drop for HotkeyRecorder {
    fn drop(&mut self) {
        self.stop_listener();
    }
}

impl HotkeyRecorder {
    pub fn is_recording(&self) -> bool {
        self.previous.is_some()
    }

    pub fn hint(&self) -> RecorderHint {
        self.hint
    }

    /// Enters recording mode. `previous` is the selection to restore if the user presses Escape.
    /// A caller must first replace `RecordCustom` with a real selection before starting.
    pub fn start(&mut self, previous: Hotkey) {
        self.stop_listener();
        self.previous = Some(previous);
        self.hint = RecorderHint::None;
    }

    /// Enters recording mode using the real OS key state as well as CPUI's keyboard input.
    /// Used by the window; [`Self::start`] is the input-only version for the unit tests.
    /// If the OS capture thread cannot start, recording is rolled back and the error is returned.
    pub fn start_with_capture(&mut self, previous: Hotkey, waker: Waker) -> Result<(), String> {
        self.start(previous);

        #[cfg(windows)]
        {
            let (sender, receiver) = mpsc::channel();
            match spawn_key_capture(sender, waker) {
                Ok(capture) => {
                    self.key_events = Some(receiver);
                    self.capture = Some(capture);
                }
                Err(error) => {
                    self.finish();
                    return Err(error);
                }
            }
        }
        #[cfg(not(windows))]
        let _ = waker;
        Ok(())
    }

    /// Cancels an active recording and returns the selection to restore, if any. Used when the
    /// window loses focus so shortcuts typed in other applications are not captured.
    pub fn cancel(&mut self) -> Option<Hotkey> {
        let previous = self.previous?;
        self.finish();
        Some(previous)
    }

    fn stop_listener(&mut self) {
        if let Some(capture) = self.capture.take() {
            capture.stop();
        }
        self.key_events = None;
    }

    /// Leaves recording mode. Stops the Windows capture thread before dropping the receiver.
    fn finish(&mut self) {
        self.stop_listener();
        self.previous = None;
        self.hint = RecorderHint::None;
    }

    /// Handles the key presses of one frame. Only call this when recording was already active at
    /// the start of the frame, so the click that selected Custom cannot itself be captured.
    pub fn handle_input(&mut self, input: &Input) -> RecordEvent {
        let Some(previous) = self.previous else {
            return RecordEvent::None;
        };

        #[cfg(windows)]
        if self
            .capture
            .as_ref()
            .is_some_and(|capture| !capture.is_running())
        {
            self.finish();
            return RecordEvent::Interrupted(
                previous,
                t!("error-recorder-interrupted").to_string(),
            );
        }

        // Real key state first: this is the path that catches Ctrl+Alt+key combinations CPUI does
        // not report. Keep the last non-terminal hint if a queued plain key is followed by another
        // key before the next frame.
        let key_events: Vec<RawKeyEvent> = self
            .key_events
            .as_ref()
            .map(|events| events.try_iter().collect())
            .unwrap_or_default();
        let mut raw_hint = None;
        for raw in key_events {
            if raw.virtual_key == VK_ESCAPE {
                self.finish();
                return RecordEvent::Cancelled(previous);
            }

            if !raw.ctrl && !raw.alt {
                self.hint = RecorderHint::NeedsModifier;
                raw_hint = Some(RecordEvent::NeedsModifier);
                continue;
            }

            let combo = KeyCombo {
                ctrl: raw.ctrl,
                alt: raw.alt,
                shift: raw.shift,
                virtual_key: raw.virtual_key,
            };
            if !combo.is_valid() {
                self.hint = RecorderHint::UnsupportedKey;
                raw_hint = Some(RecordEvent::UnsupportedKey);
                continue;
            }
            self.finish();
            return RecordEvent::Recorded(combo);
        }
        if let Some(event) = raw_hint {
            return event;
        }

        // The first non-modifier press of the frame decides the outcome. Pure modifier presses
        // arrive without a CPUI Shortcut (they only update the modifier flags), so the first
        // shortcut here is a real main key.
        let Some(shortcut) = input.shortcuts.first() else {
            return RecordEvent::None;
        };

        // Escape always cancels, with or without modifiers.
        if matches!(shortcut.key, KeyCode::Named(Key::Escape)) {
            self.finish();
            return RecordEvent::Cancelled(previous);
        }

        let modifiers = shortcut.mods;
        if !modifiers.ctrl && !modifiers.alt {
            self.hint = RecorderHint::NeedsModifier;
            return RecordEvent::NeedsModifier;
        }

        let Some(virtual_key) =
            virtual_key(shortcut.key).filter(|virtual_key| is_supported_hotkey_key(*virtual_key))
        else {
            self.hint = RecorderHint::UnsupportedKey;
            return RecordEvent::UnsupportedKey;
        };

        let combo = KeyCombo {
            ctrl: modifiers.ctrl,
            alt: modifiers.alt,
            shift: modifiers.shift,
            virtual_key,
        };
        self.finish();
        RecordEvent::Recorded(combo)
    }
}

const VK_ESCAPE: u16 = 0x1B;

#[cfg(windows)]
const RECORDER_STOP_MESSAGE: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 2;

/// Handed to the low-level hook callback on the capture thread. The callback has no user-data
/// pointer, so the current thread stores its sink here while the hook is installed.
#[cfg(windows)]
struct HookSink {
    sender: Sender<RawKeyEvent>,
    waker: Waker,
    process_id: u32,
    modifiers: ModifierState,
    capturing: Arc<AtomicBool>,
    presses: PressTracker,
}

/// Keeps the physical key-down state separately from the keys whose events this recorder has
/// swallowed. A modifier held before recording started has already delivered its original
/// key-down to the window; its auto-repeat key-downs must therefore neither be recorded nor make
/// the later key-up disappear.
#[cfg(windows)]
#[derive(Debug, Default)]
struct PressTracker {
    down: HashSet<u16>,
    swallowed: HashSet<u16>,
}

#[cfg(windows)]
impl PressTracker {
    fn new(down: HashSet<u16>) -> Self {
        Self {
            down,
            swallowed: HashSet::new(),
        }
    }

    /// Records a key-down and returns `(is_a_new_press, should_swallow)`. An auto-repeat is never
    /// a new press. While recording it is still swallowed so the interface stays inert; after
    /// recording ends only repeats of a key whose original key-down was swallowed stay swallowed.
    fn press(&mut self, virtual_key: u16, capturing: bool, ours: bool) -> (bool, bool) {
        if !self.down.insert(virtual_key) {
            return (
                false,
                ours && (capturing || self.swallowed.contains(&virtual_key)),
            );
        }
        if capturing {
            self.swallowed.insert(virtual_key);
            (true, true)
        } else {
            (true, false)
        }
    }

    /// Records a key-up and returns whether it belongs to a key-down this recorder swallowed.
    fn release(&mut self, virtual_key: u16, ours: bool) -> bool {
        self.down.remove(&virtual_key);
        self.swallowed.remove(&virtual_key) && ours
    }
}

/// Tracks physical modifier transitions in the hook thread. Low-level keyboard hooks run before
/// the asynchronous key state is guaranteed to be updated for the current event, so maintaining
/// the state from the hook's own keydown/keyup stream avoids stale modifier reads.
#[cfg(windows)]
#[derive(Debug, Clone, Copy, Default)]
struct ModifierState {
    left_ctrl: bool,
    right_ctrl: bool,
    generic_ctrl: bool,
    left_alt: bool,
    right_alt: bool,
    generic_alt: bool,
    left_shift: bool,
    right_shift: bool,
    generic_shift: bool,
}

#[cfg(windows)]
impl ModifierState {
    /// Reads the physical modifier state once when the hook is installed so a modifier already
    /// held before recording started is included in the first captured combination. Subsequent
    /// events are maintained by [`Self::update`] from the hook's own key stream.
    fn from_os() -> Self {
        use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;

        Self::from_query(|virtual_key| {
            // SAFETY: GetAsyncKeyState takes a plain virtual-key code.
            unsafe { (GetAsyncKeyState(i32::from(virtual_key)) as u16) & 0x8000 != 0 }
        })
    }

    /// Seeds the state from the OS. Only the physical left/right modifier codes are read:
    /// `GetAsyncKeyState(VK_CONTROL)` answers for either side, and seeding the generic flag from
    /// it would leave that flag stuck once the hook's side-specific key-up arrives.
    fn from_query(mut down: impl FnMut(u16) -> bool) -> Self {
        Self {
            left_ctrl: down(0xA2),   // VK_LCONTROL
            right_ctrl: down(0xA3),  // VK_RCONTROL
            generic_ctrl: false,     // only set by a generic hook event
            left_alt: down(0xA4),    // VK_LMENU
            right_alt: down(0xA5),   // VK_RMENU
            generic_alt: false,      // only set by a generic hook event
            left_shift: down(0xA0),  // VK_LSHIFT
            right_shift: down(0xA1), // VK_RSHIFT
            generic_shift: false,    // only set by a generic hook event
        }
    }

    fn update(&mut self, virtual_key: u16, down: bool) {
        match virtual_key {
            0x11 => self.generic_ctrl = down,  // VK_CONTROL
            0xA2 => self.left_ctrl = down,     // VK_LCONTROL
            0xA3 => self.right_ctrl = down,    // VK_RCONTROL
            0x12 => self.generic_alt = down,   // VK_MENU
            0xA4 => self.left_alt = down,      // VK_LMENU
            0xA5 => self.right_alt = down,     // VK_RMENU
            0x10 => self.generic_shift = down, // VK_SHIFT
            0xA0 => self.left_shift = down,    // VK_LSHIFT
            0xA1 => self.right_shift = down,   // VK_RSHIFT
            _ => {}
        }
    }

    fn ctrl(self) -> bool {
        self.left_ctrl || self.right_ctrl || self.generic_ctrl
    }

    fn alt(self) -> bool {
        self.left_alt || self.right_alt || self.generic_alt
    }

    fn shift(self) -> bool {
        self.left_shift || self.right_shift || self.generic_shift
    }
}

#[cfg(windows)]
thread_local! {
    static HOOK_SINK: RefCell<Option<HookSink>> = const { RefCell::new(None) };
}

/// Marks the capture thread alive while `capture_keys` runs. Dropping the guard clears the
/// running flag and wakes the UI even if the thread unwinds after reporting ready, so recording
/// cannot stay stuck waiting for a dead thread. A clean stop disables the wake-up.
#[cfg(windows)]
struct RunningGuard {
    running: Arc<AtomicBool>,
    capturing: Arc<AtomicBool>,
    waker: Waker,
    notify: bool,
}

#[cfg(windows)]
impl Drop for RunningGuard {
    fn drop(&mut self) {
        self.capturing.store(false, Ordering::Release);
        self.running.store(false, Ordering::Release);
        if self.notify {
            self.waker.wake();
        }
    }
}

/// Main keys the hook reports to the recorder. Every non-modifier key is reported so unsupported
/// keys can produce the "key not supported" hint; modifier keys themselves never become a
/// recorded "main key".
#[cfg(windows)]
fn is_reportable_virtual_key(virtual_key: u16) -> bool {
    !matches!(
        virtual_key,
        0x10 | 0x11 | 0x12 | 0x5B | 0x5C | 0x5D | 0xA0..=0xA5
    )
}

/// The keys that are physically down when the hook is installed. A key already held at that
/// moment already delivered its key-down earlier, so its first repeat must not be mistaken for a
/// new press.
#[cfg(windows)]
fn keys_down_at_start() -> HashSet<u16> {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;

    // 0x01..=0x07 are mouse buttons, which never arrive through this keyboard hook.
    (0x08..=0xFEu16)
        .filter(|&virtual_key| {
            // SAFETY: GetAsyncKeyState takes a plain virtual-key code.
            unsafe { (GetAsyncKeyState(i32::from(virtual_key)) as u16) & 0x8000 != 0 }
        })
        .collect()
}

/// Startup handoff from the capture thread to the UI thread. The shared fields let the UI
/// cancel a startup that missed its deadline even if the thread has not reported its id yet.
#[cfg(windows)]
struct CaptureStart {
    ready: Sender<Result<u32, String>>,
    running: Arc<AtomicBool>,
    capturing: Arc<AtomicBool>,
    hook: Arc<AtomicUsize>,
    thread_id: Arc<AtomicU32>,
    canceled: Arc<AtomicBool>,
}

#[cfg(windows)]
struct HookGuard {
    slot: Arc<AtomicUsize>,
}

#[cfg(windows)]
impl HookGuard {
    fn new(slot: Arc<AtomicUsize>, hook: windows::Win32::UI::WindowsAndMessaging::HHOOK) -> Self {
        slot.store(hook.0 as usize, Ordering::Release);
        Self { slot }
    }
}

#[cfg(windows)]
impl Drop for HookGuard {
    fn drop(&mut self) {
        unhook_installed(&self.slot);
    }
}

/// Removes the installed keyboard hook, taking ownership of the handle atomically so the capture
/// thread and the UI thread cannot both unhook it. `UnhookWindowsHookEx` may be called from any
/// thread, so a timed-out capture thread can still release its hook promptly.
#[cfg(windows)]
fn unhook_installed(slot: &AtomicUsize) {
    use windows::Win32::UI::WindowsAndMessaging::{HHOOK, UnhookWindowsHookEx};

    let raw = slot.swap(0, Ordering::AcqRel);
    if raw != 0 {
        // SAFETY: the handle came from SetWindowsHookExW and the swap guarantees one unhook.
        unsafe {
            let _ = UnhookWindowsHookEx(HHOOK(raw as *mut core::ffi::c_void));
        }
    }
}

#[cfg(windows)]
fn spawn_key_capture(sender: Sender<RawKeyEvent>, waker: Waker) -> Result<CaptureThread, String> {
    let (ready_sender, ready) = mpsc::channel::<Result<u32, String>>();
    let running = Arc::new(AtomicBool::new(true));
    let capturing = Arc::new(AtomicBool::new(true));
    let hook = Arc::new(AtomicUsize::new(0));
    let thread_id = Arc::new(AtomicU32::new(0));
    let canceled = Arc::new(AtomicBool::new(false));
    let start = CaptureStart {
        ready: ready_sender,
        running: Arc::clone(&running),
        capturing: Arc::clone(&capturing),
        hook: Arc::clone(&hook),
        thread_id: Arc::clone(&thread_id),
        canceled: Arc::clone(&canceled),
    };
    let thread = thread::Builder::new()
        .name("auto-mouse-key-recording".to_owned())
        .spawn(move || capture_keys(sender, waker, start))
        .map_err(|error| {
            t!("error-start-recorder-thread", detail = error.to_string()).to_string()
        })?;

    let (thread_id, thread) = crate::threading::await_worker_start(
        thread,
        ready,
        &thread_id,
        &canceled,
        START_TIMEOUT,
        RECORDER_STOP_MESSAGE,
        "key recorder",
        || {
            // The hook may still be installed by a thread that missed the deadline. Stop it
            // from recording and unhook immediately instead of leaving a low-level hook behind
            // if the thread is stuck.
            capturing.store(false, Ordering::Release);
            unhook_installed(&hook);
        },
    )
    .map_err(|error| match error {
        crate::threading::StartError::Failed(error) => error,
        crate::threading::StartError::Stopped => t!("error-recorder-thread-stopped").to_string(),
        crate::threading::StartError::TimedOut => t!("error-recorder-start-timeout").to_string(),
    })?;
    Ok(CaptureThread {
        thread_id,
        running,
        capturing,
        hook,
        thread: Some(thread),
    })
}

#[cfg(windows)]
fn capture_keys(sender: Sender<RawKeyEvent>, waker: Waker, start: CaptureStart) {
    use windows::Win32::Foundation::HINSTANCE;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
    use windows::Win32::UI::WindowsAndMessaging::{SetWindowsHookExW, WH_KEYBOARD_LL};

    let CaptureStart {
        ready,
        running,
        capturing,
        hook: hook_slot,
        thread_id: started_thread_id,
        canceled,
    } = start;

    // Create the thread's message queue first so the hook can deliver callbacks immediately and
    // the UI can post the stop message as soon as the thread reports its id.
    let message = create_thread_queue();

    let mut guard = RunningGuard {
        running,
        capturing: Arc::clone(&capturing),
        waker: waker.clone(),
        notify: true,
    };
    // SAFETY: GetCurrentThreadId has no preconditions.
    let thread_id = unsafe { GetCurrentThreadId() };
    started_thread_id.store(thread_id, Ordering::SeqCst);
    if canceled.load(Ordering::SeqCst) {
        // The UI gave up before the capture thread reached this point.
        guard.notify = false;
        return;
    }
    // SAFETY: GetCurrentProcessId has no preconditions.
    let process_id = unsafe { GetCurrentProcessId() };
    HOOK_SINK.with(|sink| {
        *sink.borrow_mut() = Some(HookSink {
            sender,
            waker,
            process_id,
            modifiers: ModifierState::from_os(),
            capturing,
            presses: PressTracker::new(keys_down_at_start()),
        });
    });

    let installed = unsafe { GetModuleHandleW(None) }.and_then(|module| {
        // SAFETY: the callback lives in this module and the thread owns a message queue.
        unsafe {
            SetWindowsHookExW(
                WH_KEYBOARD_LL,
                Some(keyboard_hook),
                Some(HINSTANCE(module.0)),
                0,
            )
        }
    });
    let hook = match installed {
        Ok(hook) => hook,
        Err(error) => {
            HOOK_SINK.with(|sink| *sink.borrow_mut() = None);
            // The startup handshake reports this failure directly; no state change needs a
            // wake-up on top of the error reply.
            guard.notify = false;
            let _ = ready.send(Err(t!(
                "error-install-key-hook",
                detail = error.to_string()
            )
            .to_string()));
            return;
        }
    };
    let _hook_guard = HookGuard::new(hook_slot, hook);

    if ready.send(Ok(thread_id)).is_err() {
        // The UI gave up while the hook was being installed. Drop the guard to remove it.
        HOOK_SINK.with(|sink| *sink.borrow_mut() = None);
        guard.notify = false;
        return;
    }

    if run_message_loop(message, RECORDER_STOP_MESSAGE, |_| {}) == MessageLoopExit::StopMessage {
        guard.notify = false;
    }

    HOOK_SINK.with(|sink| *sink.borrow_mut() = None);
    // Dropping the hook guard removes the hook. The running guard clears the running flag and,
    // on an unexpected exit, wakes the UI so recording ends immediately and shows an error.
}

/// Whether `window` belongs to this process. A hook callback runs on the capture thread, but the
/// foreground window still identifies whether the user is interacting with this app.
#[cfg(windows)]
fn foreground_belongs_to_process(process_id: u32) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

    // SAFETY: both calls take plain window handles and a valid out pointer.
    let window = unsafe { GetForegroundWindow() };
    if window.0.is_null() {
        return false;
    }
    let mut foreground_process = 0u32;
    // SAFETY: `foreground_process` is a valid pointer for the duration of the call.
    unsafe {
        GetWindowThreadProcessId(window, Some(&mut foreground_process));
    }
    foreground_process == process_id
}

/// Low-level keyboard hook callback. It reports each recordable main-key press together with the
/// modifier state at that exact moment, and swallows keyboard events while recording so system
/// shortcuts (Alt+F4, Alt+Tab, ...) and the app's own controls cannot react to the captured keys.
#[cfg(windows)]
unsafe extern "system" fn keyboard_hook(
    code: i32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::Foundation::LRESULT;
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, KBDLLHOOKSTRUCT, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
    };

    if code < 0 {
        // SAFETY: the documentation requires passing negative-code events to the next hook.
        return unsafe { CallNextHookEx(None, code, wparam, lparam) };
    }

    let message = wparam.0 as u32;
    let key_down = message == WM_KEYDOWN || message == WM_SYSKEYDOWN;
    let key_up = message == WM_KEYUP || message == WM_SYSKEYUP;
    if !key_down && !key_up {
        // SAFETY: forward non-key events unchanged.
        return unsafe { CallNextHookEx(None, code, wparam, lparam) };
    }

    // SAFETY: for a low-level keyboard hook with code >= 0, lparam points to a valid
    // KBDLLHOOKSTRUCT for the duration of this callback.
    let keyboard = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
    let virtual_key = u16::try_from(keyboard.vkCode).ok();

    // Once focus has moved to another application (mouse click on another window), never record
    // or swallow its keyboard input even if this frame has not yet cancelled the recording.
    // The shared `capturing` flag lets the UI stop swallowing immediately when recording ends,
    // even if a stuck capture thread has to be detached.
    let swallow = HOOK_SINK
        .try_with(|sink| {
            let Ok(mut sink) = sink.try_borrow_mut() else {
                return false;
            };
            let Some(sink) = sink.as_mut() else {
                return false;
            };
            let ours = foreground_belongs_to_process(sink.process_id);
            let capturing = ours && sink.capturing.load(Ordering::Acquire);
            let Some(virtual_key) = virtual_key else {
                return key_down && capturing;
            };

            // Track physical modifier transitions even while another app has focus, so a
            // modifier held or released outside this window does not leave a stale flag when
            // focus returns. Only keys pressed inside this app are reported as recordings.
            sink.modifiers.update(virtual_key, key_down);
            if key_down {
                let (is_new_press, swallow) = sink.presses.press(virtual_key, capturing, ours);
                if is_new_press && capturing && is_reportable_virtual_key(virtual_key) {
                    let event = RawKeyEvent {
                        virtual_key,
                        ctrl: sink.modifiers.ctrl(),
                        alt: sink.modifiers.alt(),
                        shift: sink.modifiers.shift(),
                    };
                    let _ = sink.sender.send(event);
                    sink.waker.wake();
                }
                swallow
            } else {
                // Only swallow the matching key-up for a key-down that was actually swallowed.
                // Keys already held before recording started keep their normal key-up, so the
                // foreground window cannot be left with a stuck modifier.
                sink.presses.release(virtual_key, ours)
            }
        })
        .unwrap_or(false);

    if swallow {
        // Swallow key events while recording, including modifier keys and matching key-ups, so
        // system shortcuts (Alt+F4, Alt+Tab, ...) and the app's controls cannot react.
        LRESULT(1)
    } else {
        // SAFETY: forward events for other applications unchanged.
        unsafe { CallNextHookEx(None, code, wparam, lparam) }
    }
}

fn virtual_key(key: KeyCode) -> Option<u16> {
    match key {
        KeyCode::Char(ch) => character_virtual_key(ch),
        KeyCode::Named(key) => named_key_virtual_key(key),
    }
}

#[cfg(windows)]
fn character_virtual_key(ch: char) -> Option<u16> {
    use windows::Win32::UI::Input::KeyboardAndMouse::VkKeyScanW;

    // VkKeyScanW only knows characters representable in the current keyboard layout. It returns
    // -1 when the layout cannot type the character. The low byte is the virtual key; the high
    // byte describes shift states, which we already have from CPUI's actual modifier state.
    let code = u16::try_from(u32::from(ch)).ok()?;
    // SAFETY: VkKeyScanW has no pointer arguments or other preconditions.
    let scan = unsafe { VkKeyScanW(code) };
    if scan == -1 {
        None
    } else {
        Some((scan as u16) & 0x00FF)
    }
}

#[cfg(not(windows))]
fn character_virtual_key(ch: char) -> Option<u16> {
    if ch.is_ascii_alphanumeric() {
        Some(ch.to_ascii_uppercase() as u16)
    } else {
        None
    }
}
#[cfg(test)]
#[path = "hotkey_record_tests.rs"]
mod tests;
