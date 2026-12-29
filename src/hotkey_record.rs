//! Captures a custom global-hotkey combination from keyboard input.
//!
//! On Windows, Winit/CPUI can fail to deliver keys pressed with Ctrl+Alt together (the pair is
//! treated like AltGr by the Windows keyboard stack), and another program's registered global
//! hotkey can consume the main key before this window sees it. While recording, a tiny capture
//! thread therefore registers for background raw keyboard input and reads every key transition
//! with its modifier state. While a modifier chord is held it also polls `GetAsyncKeyState` so a
//! main key consumed by another app's shortcut handler is still captured. CPUI's per-frame
//! shortcuts remain as a fallback for input paths raw input cannot see (for example window
//! messages posted directly by tests).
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
use std::thread;

use cpui::{Input, Key, KeyCode, Waker, t};

use crate::config::{Hotkey, KeyCombo, is_supported_hotkey_key, named_key_virtual_key};
#[cfg(windows)]
use crate::threading::{MessageLoopExit, START_TIMEOUT, create_thread_queue};
use crate::threading::{STOP_TIMEOUT, WorkerThread};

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

/// A real key transition reported by the Windows capture thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RawKeyEvent {
    virtual_key: u16,
    ctrl: bool,
    alt: bool,
    shift: bool,
}

struct CaptureThread {
    worker: WorkerThread,
    /// Shared with the raw-input window; clearing it immediately stops recording even if the
    /// capture thread cannot be joined and is left detached.
    #[cfg(windows)]
    capturing: Arc<AtomicBool>,
    /// The hidden capture window, shared with the capture thread so cleanup can still be requested
    /// if the thread misses the stop timeout.
    #[cfg(windows)]
    window: Arc<AtomicUsize>,
}

impl CaptureThread {
    #[cfg(windows)]
    fn is_running(&self) -> bool {
        self.worker.is_running()
    }

    fn stop(mut self) {
        #[cfg(windows)]
        {
            self.capturing.store(false, Ordering::Release);
            self.worker
                .request_stop(RECORDER_STOP_MESSAGE, "key recorder");
        }
        if self.worker.join_or_detach(STOP_TIMEOUT, "key recorder") {
            // Ask a stuck capture thread to close its raw-input window instead of leaving capture
            // active. The callback also checks `capturing`, which is already false.
            #[cfg(windows)]
            close_capture_window(&self.window);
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

/// Makes each capture window class unique even if a cleaning-up thread is still alive and
/// Windows has already recycled a thread id for the next recorder.
#[cfg(windows)]
static CAPTURE_CLASS_SEQUENCE: AtomicUsize = AtomicUsize::new(0);

/// Handed to the raw-input window on the capture thread. The window procedure has no user-data
/// pointer, so the current thread stores its sink here while recording captures input.
#[cfg(windows)]
struct RawSink {
    sender: Sender<RawKeyEvent>,
    waker: Waker,
    process_id: u32,
    modifiers: ModifierState,
    capturing: Arc<AtomicBool>,
    presses: PressTracker,
    /// Whether the current Ctrl/Alt/Shift chord began while this window had focus. This lets the
    /// recorder capture the main key of a chord whose shortcut handler moved focus to another app.
    chord_in_progress: bool,
}

/// Keeps the physical key-down state separately from keys captured by this recording. A modifier
/// held before recording started has already delivered its original key-down before capture
/// began; its auto-repeat key-downs must therefore not be recorded as new presses.
#[cfg(windows)]
#[derive(Debug, Default)]
struct PressTracker {
    down: HashSet<u16>,
    captured: HashSet<u16>,
}

#[cfg(windows)]
impl PressTracker {
    fn new(down: HashSet<u16>) -> Self {
        Self {
            down,
            captured: HashSet::new(),
        }
    }

    /// Records a key-down and returns `(is_a_new_press, is_captured_or_repeating)`. An auto-repeat
    /// is never a new press. Repeats of a captured key stay marked so a later key-up can be paired
    /// with the key-down that started the recording.
    fn press(&mut self, virtual_key: u16, capturing: bool) -> (bool, bool) {
        if !self.down.insert(virtual_key) {
            return (false, capturing || self.captured.contains(&virtual_key));
        }
        if capturing {
            self.captured.insert(virtual_key);
            (true, true)
        } else {
            (true, false)
        }
    }

    /// Records a key-up and returns whether it belongs to a key captured by this recording.
    fn release(&mut self, virtual_key: u16) -> bool {
        self.down.remove(&virtual_key);
        self.captured.remove(&virtual_key)
    }
}

/// Tracks physical modifier transitions from the capture thread's own keydown/keyup stream.
#[cfg(windows)]
#[derive(Debug, Clone, Copy, Default)]
struct ModifierState(u16);

#[cfg(windows)]
impl ModifierState {
    const LEFT_CTRL: u16 = 1 << 0; // VK_LCONTROL
    const RIGHT_CTRL: u16 = 1 << 1; // VK_RCONTROL
    const GENERIC_CTRL: u16 = 1 << 2; // VK_CONTROL
    const LEFT_ALT: u16 = 1 << 3; // VK_LMENU
    const RIGHT_ALT: u16 = 1 << 4; // VK_RMENU
    const GENERIC_ALT: u16 = 1 << 5; // VK_MENU
    const LEFT_SHIFT: u16 = 1 << 6; // VK_LSHIFT
    const RIGHT_SHIFT: u16 = 1 << 7; // VK_RSHIFT
    const GENERIC_SHIFT: u16 = 1 << 8; // VK_SHIFT
    const CTRL_MASK: u16 = Self::LEFT_CTRL | Self::RIGHT_CTRL | Self::GENERIC_CTRL;
    const ALT_MASK: u16 = Self::LEFT_ALT | Self::RIGHT_ALT | Self::GENERIC_ALT;
    const SHIFT_MASK: u16 = Self::LEFT_SHIFT | Self::RIGHT_SHIFT | Self::GENERIC_SHIFT;

    /// Reads the physical modifier state once when capture starts so a modifier already
    /// held before recording started is included in the first captured combination. Subsequent
    /// events are maintained by [`Self::update`] from the capture thread's own key stream.
    fn from_os() -> Self {
        use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;

        Self::from_query(|virtual_key| {
            // SAFETY: GetAsyncKeyState takes a plain virtual-key code.
            unsafe { (GetAsyncKeyState(i32::from(virtual_key)) as u16) & 0x8000 != 0 }
        })
    }

    /// Seeds the state from the OS. Only the physical left/right modifier codes are read:
    /// `GetAsyncKeyState(VK_CONTROL)` answers for either side, and seeding the generic flag from
    /// it would leave that flag stuck once the side-specific key-up arrives.
    fn from_query(mut down: impl FnMut(u16) -> bool) -> Self {
        let mut state = Self::default();
        for (virtual_key, bit) in [
            (0xA2, Self::LEFT_CTRL),
            (0xA3, Self::RIGHT_CTRL),
            (0xA4, Self::LEFT_ALT),
            (0xA5, Self::RIGHT_ALT),
            (0xA0, Self::LEFT_SHIFT),
            (0xA1, Self::RIGHT_SHIFT),
        ] {
            if down(virtual_key) {
                state.0 |= bit;
            }
        }
        state
    }

    fn update(&mut self, virtual_key: u16, down: bool) {
        let bit = match virtual_key {
            0x11 => Self::GENERIC_CTRL,
            0xA2 => Self::LEFT_CTRL,
            0xA3 => Self::RIGHT_CTRL,
            0x12 => Self::GENERIC_ALT,
            0xA4 => Self::LEFT_ALT,
            0xA5 => Self::RIGHT_ALT,
            0x10 => Self::GENERIC_SHIFT,
            0xA0 => Self::LEFT_SHIFT,
            0xA1 => Self::RIGHT_SHIFT,
            _ => return,
        };
        if down {
            self.0 |= bit;
        } else {
            self.0 &= !bit;
        }
    }

    fn ctrl(self) -> bool {
        self.0 & Self::CTRL_MASK != 0
    }

    fn alt(self) -> bool {
        self.0 & Self::ALT_MASK != 0
    }

    fn shift(self) -> bool {
        self.0 & Self::SHIFT_MASK != 0
    }
}

#[cfg(windows)]
thread_local! {
    static RAW_SINK: RefCell<Option<RawSink>> = const { RefCell::new(None) };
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

/// Main keys the capture thread reports to the recorder. Every non-modifier key is reported so unsupported
/// keys can produce the "key not supported" hint; modifier keys themselves never become a
/// recorded "main key".
#[cfg(windows)]
fn is_reportable_virtual_key(virtual_key: u16) -> bool {
    !is_modifier_virtual_key(virtual_key)
}

/// Modifier keys that never become a recorded main key. Win is included so it stays inert while
/// recording, but it cannot start a chord because a valid custom hotkey needs Ctrl or Alt.
#[cfg(windows)]
fn is_modifier_virtual_key(virtual_key: u16) -> bool {
    matches!(
        virtual_key,
        0x10 | 0x11 | 0x12 | 0x5B | 0x5C | 0x5D | 0xA0..=0xA5
    )
}

/// Ctrl, Alt or Shift. Pressing one of these while this window has focus marks a chord as
/// belonging to this window, so its main key is still captured if handling the shortcut moves
/// focus to another application first.
#[cfg(windows)]
fn is_chord_modifier(virtual_key: u16) -> bool {
    matches!(virtual_key, 0x10 | 0x11 | 0x12 | 0xA0..=0xA5)
}

/// Updates the in-progress chord state after `modifiers` has been updated for this key event and
/// returns whether the event belongs to the recording. A global shortcut handled by another app
/// can move focus to that app before the main key of the combination reaches this capture thread.
/// The modifiers were already pressed in this window, so the chord stays owned by this recording
/// even though the foreground has changed. A fresh key pressed after focus moved to another app
/// never starts a chord and is therefore not recorded.
#[cfg(windows)]
fn update_chord_and_capture(
    chord_in_progress: &mut bool,
    virtual_key: u16,
    key_down: bool,
    recording: bool,
    ours: bool,
    modifiers: ModifierState,
) -> bool {
    if !recording {
        *chord_in_progress = false;
        return false;
    }
    if key_down && ours && is_chord_modifier(virtual_key) {
        *chord_in_progress = true;
    } else if !key_down && !modifiers.ctrl() && !modifiers.alt() && !modifiers.shift() {
        *chord_in_progress = false;
    }
    ours || *chord_in_progress
}

/// The keys that are physically down when capture starts. A key already held at that
/// moment already delivered its key-down earlier, so its first repeat must not be mistaken for a
/// new press.
#[cfg(windows)]
fn keys_down_at_start() -> HashSet<u16> {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;

    // 0x01..=0x07 are mouse buttons, which never arrive through keyboard raw input.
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
    window: Arc<AtomicUsize>,
    thread_id: Arc<AtomicU32>,
    canceled: Arc<AtomicBool>,
}

#[cfg(windows)]
struct WindowClassGuard {
    instance: windows::Win32::Foundation::HINSTANCE,
    class_name: Vec<u16>,
}

#[cfg(windows)]
impl WindowClassGuard {
    fn new(class_name: Vec<u16>, instance: windows::Win32::Foundation::HINSTANCE) -> Self {
        Self {
            instance,
            class_name,
        }
    }

    fn wide_name(&self) -> windows::core::PCWSTR {
        windows::core::PCWSTR(self.class_name.as_ptr())
    }
}

#[cfg(windows)]
impl Drop for WindowClassGuard {
    fn drop(&mut self) {
        use windows::Win32::UI::WindowsAndMessaging::UnregisterClassW;

        // SAFETY: the class belongs to this module and the name is NUL-terminated. Any window
        // created from it is destroyed before this field is dropped.
        unsafe {
            let _ = UnregisterClassW(self.wide_name(), Some(self.instance));
        }
    }
}

#[cfg(windows)]
struct WindowGuard {
    slot: Arc<AtomicUsize>,
    window: windows::Win32::Foundation::HWND,
    /// Dropped after `WindowGuard::drop` has destroyed the window.
    _class: WindowClassGuard,
}

#[cfg(windows)]
impl WindowGuard {
    fn new(
        slot: Arc<AtomicUsize>,
        window: windows::Win32::Foundation::HWND,
        class: WindowClassGuard,
    ) -> Self {
        slot.store(window.0 as usize, Ordering::Release);
        Self {
            slot,
            window,
            _class: class,
        }
    }
}

#[cfg(windows)]
impl Drop for WindowGuard {
    fn drop(&mut self) {
        use windows::Win32::UI::Input::{RIDEV_REMOVE, RegisterRawInputDevices};

        self.slot.swap(0, Ordering::AcqRel);
        // SAFETY: the handle is the hidden window created on this capture thread. Destroying
        // it from that same thread also removes its raw-input registration. This also runs
        // when a close was requested after a stop timeout, so the class is always released.
        unsafe {
            let remove = windows::Win32::UI::Input::RAWINPUTDEVICE {
                usUsagePage: 0x01,
                usUsage: 0x06,
                dwFlags: RIDEV_REMOVE,
                hwndTarget: windows::Win32::Foundation::HWND::default(),
            };
            let _ = RegisterRawInputDevices(
                &[remove],
                std::mem::size_of::<windows::Win32::UI::Input::RAWINPUTDEVICE>() as u32,
            );
            let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(self.window);
        }
    }
}

/// Asks the capture thread to close its hidden window when the normal stop handshake timed out.
/// A window can only be destroyed by its owning thread, so this posts WM_CLOSE instead.
#[cfg(windows)]
fn close_capture_window(slot: &AtomicUsize) {
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};

    let raw = slot.swap(0, Ordering::AcqRel);
    if raw != 0 {
        // SAFETY: the handle is a live window while the capture thread owns it.
        unsafe {
            let _ = PostMessageW(
                Some(HWND(raw as *mut core::ffi::c_void)),
                WM_CLOSE,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

#[cfg(windows)]
fn spawn_key_capture(sender: Sender<RawKeyEvent>, waker: Waker) -> Result<CaptureThread, String> {
    let (ready_sender, ready) = mpsc::channel::<Result<u32, String>>();
    let running = Arc::new(AtomicBool::new(true));
    let capturing = Arc::new(AtomicBool::new(true));
    let window = Arc::new(AtomicUsize::new(0));
    let thread_id = Arc::new(AtomicU32::new(0));
    let canceled = Arc::new(AtomicBool::new(false));
    let start = CaptureStart {
        ready: ready_sender,
        running: Arc::clone(&running),
        capturing: Arc::clone(&capturing),
        window: Arc::clone(&window),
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
            // Stop recording immediately even if the capture thread missed the deadline, and ask
            // its raw-input window to close.
            capturing.store(false, Ordering::Release);
            close_capture_window(&window);
        },
    )
    .map_err(|error| match error {
        crate::threading::StartError::Failed(error) => error,
        crate::threading::StartError::Stopped => t!("error-recorder-thread-stopped").to_string(),
        crate::threading::StartError::TimedOut => t!("error-recorder-start-timeout").to_string(),
    })?;
    Ok(CaptureThread {
        worker: WorkerThread {
            thread_id,
            running,
            thread: Some(thread),
        },
        capturing,
        window,
    })
}

#[cfg(windows)]
fn capture_keys(sender: Sender<RawKeyEvent>, waker: Waker, start: CaptureStart) {
    use windows::Win32::Foundation::{HINSTANCE, HWND};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
    use windows::Win32::UI::Input::{RAWINPUTDEVICE, RIDEV_INPUTSINK, RegisterRawInputDevices};
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, RegisterClassExW, WINDOW_EX_STYLE, WNDCLASSEXW, WS_OVERLAPPED,
    };
    use windows::core::{PCWSTR, w};

    let CaptureStart {
        ready,
        running,
        capturing,
        window: window_slot,
        thread_id: started_thread_id,
        canceled,
    } = start;

    // Create the thread's message queue first so raw-input messages can be delivered and the UI
    // can post the stop message as soon as the thread reports its id.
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
    let modifiers = ModifierState::from_os();
    let keys_down = keys_down_at_start();
    RAW_SINK.with(|sink| {
        *sink.borrow_mut() = Some(RawSink {
            sender,
            waker,
            process_id,
            modifiers,
            capturing,
            presses: PressTracker::new(keys_down),
            // Modifiers already held when recording starts also belong to the in-progress chord.
            chord_in_progress: modifiers.ctrl() || modifiers.alt(),
        });
    });

    // Raw input is delivered to this hidden window even while another application has focus or
    // has claimed the combination with RegisterHotKey. Unlike a low-level hook it never swallows
    // keys, so another program may still handle the shortcut; the captured combination then goes
    // through normal registration, conflict reporting and rollback.
    let setup = (|| -> Result<(HWND, WindowClassGuard), String> {
        let module = unsafe { GetModuleHandleW(None) }.map_err(|error| {
            t!("error-install-key-hook", detail = error.to_string()).to_string()
        })?;
        let sequence = CAPTURE_CLASS_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let class_name: Vec<u16> =
            format!("autoMouseClickHotkeyCapture_{process_id}_{thread_id}_{sequence}\0")
                .encode_utf16()
                .collect();
        let window_class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(raw_input_wndproc),
            hInstance: HINSTANCE(module.0),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        // SAFETY: the class name and window procedure remain valid for the lifetime of the class.
        if unsafe { RegisterClassExW(&window_class) } == 0 {
            return Err(t!(
                "error-install-key-hook",
                detail = windows::core::Error::from_thread().to_string()
            )
            .to_string());
        }
        // From here on the class must be unregistered on every exit, including setup failures.
        let class_guard = WindowClassGuard::new(class_name, HINSTANCE(module.0));
        // SAFETY: all pointers are valid; the window is hidden and never shown.
        let window = unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                class_guard.wide_name(),
                w!("autoMouseClick hotkey capture"),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(HINSTANCE(module.0)),
                None,
            )
        }
        .map_err(|error| t!("error-install-key-hook", detail = error.to_string()).to_string())?;
        let device = RAWINPUTDEVICE {
            usUsagePage: 0x01,
            usUsage: 0x06,
            dwFlags: RIDEV_INPUTSINK,
            hwndTarget: window,
        };
        // SAFETY: the device array and target window are valid for this call.
        if let Err(error) = unsafe {
            RegisterRawInputDevices(&[device], std::mem::size_of::<RAWINPUTDEVICE>() as u32)
        } {
            // SAFETY: `window` was created on this thread and no raw-input registration succeeded.
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(window);
            }
            return Err(t!("error-install-key-hook", detail = error.to_string()).to_string());
        }
        Ok((window, class_guard))
    })();
    let (window, class_guard) = match setup {
        Ok(found) => found,
        Err(error) => {
            RAW_SINK.with(|sink| *sink.borrow_mut() = None);
            guard.notify = false;
            let _ = ready.send(Err(error));
            return;
        }
    };
    let _window_guard = WindowGuard::new(window_slot, window, class_guard);

    if ready.send(Ok(thread_id)).is_err() {
        // The UI gave up while the raw-input window was being created.
        RAW_SINK.with(|sink| *sink.borrow_mut() = None);
        guard.notify = false;
        return;
    }

    if run_raw_capture_loop(message, RECORDER_STOP_MESSAGE) == MessageLoopExit::StopMessage {
        guard.notify = false;
    }

    RAW_SINK.with(|sink| *sink.borrow_mut() = None);
    // Dropping the window guard removes the raw-input registration and hidden window. The running
    // guard clears the running flag and, on an unexpected exit, wakes the UI so recording ends
    // immediately and shows an error.
}

#[cfg(windows)]
fn run_raw_capture_loop(
    mut message: windows::Win32::UI::WindowsAndMessaging::MSG,
    stop_message: u32,
) -> MessageLoopExit {
    use windows::Win32::System::Threading::Sleep;
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, PM_REMOVE, PeekMessageW, TranslateMessage, WM_QUIT,
    };

    loop {
        let mut had_message = false;
        // SAFETY: `message` is a valid MSG owned by this thread.
        while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool() {
            had_message = true;
            if message.message == stop_message {
                return MessageLoopExit::StopMessage;
            }
            if message.message == WM_QUIT {
                return MessageLoopExit::Quit;
            }
            // SAFETY: the message was retrieved for this thread.
            unsafe {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        poll_physical_keys();
        if !had_message {
            // Raw input arrives as window messages. The polling pass only covers a main key
            // consumed by another app's shortcut handler, so a short sleep is enough; spinning
            // here burned a full CPU core for as long as a modifier was held.
            // SAFETY: Sleep only yields this capture thread while waiting for input.
            unsafe { Sleep(1) };
        }
    }
}

/// Whether `window` belongs to this process. Raw-input packets arrive on the capture thread, but
/// the foreground window still identifies whether the user is interacting with this app.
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

/// Hidden window procedure receiving global raw keyboard input while recording.
#[cfg(windows)]
unsafe extern "system" fn raw_input_wndproc(
    hwnd: windows::Win32::Foundation::HWND,
    message: u32,
    wparam: windows::Win32::Foundation::WPARAM,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::Foundation::LRESULT;
    use windows::Win32::UI::WindowsAndMessaging::{
        DefWindowProcW, PostQuitMessage, WM_DESTROY, WM_INPUT,
    };

    if message == WM_INPUT {
        // SAFETY: WM_INPUT carries the HRAWINPUT handle in lparam.
        let raw = windows::Win32::UI::Input::HRAWINPUT(lparam.0 as *mut core::ffi::c_void);
        record_raw_keyboard_input(raw);
        // SAFETY: DefWindowProcW handles cleanup for WM_INPUT.
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    }
    if message == WM_DESTROY {
        // SAFETY: PostQuitMessage has no preconditions.
        unsafe { PostQuitMessage(0) };
        return LRESULT(0);
    }
    // SAFETY: the window procedure forwards all other messages unchanged.
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

/// Reads one raw-input packet and reports a new keyboard press to the recorder.
#[cfg(windows)]
fn record_raw_keyboard_input(raw_input: windows::Win32::UI::Input::HRAWINPUT) {
    use windows::Win32::UI::Input::{
        GetRawInputData, RAWINPUT, RAWINPUTHEADER, RID_INPUT, RIM_TYPEKEYBOARD,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
    };

    let mut raw = RAWINPUT::default();
    let mut size = std::mem::size_of::<RAWINPUT>() as u32;
    // SAFETY: `raw` is a valid RAWINPUT buffer of `size` bytes.
    let copied = unsafe {
        GetRawInputData(
            raw_input,
            RID_INPUT,
            Some(&mut raw as *mut RAWINPUT as *mut core::ffi::c_void),
            &mut size,
            std::mem::size_of::<RAWINPUTHEADER>() as u32,
        )
    };
    if copied == 0 || copied == u32::MAX || raw.header.dwType != RIM_TYPEKEYBOARD.0 {
        return;
    }
    // SAFETY: the header identifies this packet as a keyboard event.
    let keyboard = unsafe { raw.data.keyboard };
    let virtual_key = keyboard.VKey;
    if virtual_key == 0 {
        return;
    }
    let key_down = keyboard.Message == WM_KEYDOWN || keyboard.Message == WM_SYSKEYDOWN;
    let key_up = keyboard.Message == WM_KEYUP || keyboard.Message == WM_SYSKEYUP;
    if !key_down && !key_up {
        return;
    }

    handle_raw_key_event(virtual_key, key_down);
}

#[cfg(windows)]
fn handle_raw_key_event(virtual_key: u16, key_down: bool) {
    let _ = RAW_SINK.try_with(|sink| {
        let Ok(mut sink) = sink.try_borrow_mut() else {
            return;
        };
        let Some(sink) = sink.as_mut() else {
            return;
        };
        handle_sink_key(sink, virtual_key, key_down);
    });
}

#[cfg(windows)]
fn handle_sink_key(sink: &mut RawSink, virtual_key: u16, key_down: bool) {
    let recording = sink.capturing.load(Ordering::Acquire);
    let ours = foreground_belongs_to_process(sink.process_id);
    sink.modifiers.update(virtual_key, key_down);
    let capturing = update_chord_and_capture(
        &mut sink.chord_in_progress,
        virtual_key,
        key_down,
        recording,
        ours,
        sink.modifiers,
    );
    if key_down {
        let (is_new_press, _) = sink.presses.press(virtual_key, capturing);
        if is_new_press && capturing && is_reportable_virtual_key(virtual_key) {
            let event = RawKeyEvent {
                virtual_key,
                ctrl: sink.modifiers.ctrl(),
                alt: sink.modifiers.alt(),
                shift: sink.modifiers.shift(),
            };
            let _ = sink.sender.send(event);
            sink.waker.wake();
            // The captured main key completes this chord. Any further key pressed after focus
            // moved away belongs to the other application, not to this recording.
            sink.chord_in_progress = false;
        }
    } else {
        let _ = sink.presses.release(virtual_key);
    }
}

/// Polls the physical key state as a fallback while a modifier chord is in progress. Some
/// shortcut handlers (for example a system hotkey owned by another application) consume the
/// main key-down before it reaches raw input, while its modifier key-downs and key-up still do.
/// Reading the OS key state catches that main key without relying on a low-level hook callback.
#[cfg(windows)]
fn poll_physical_keys() {
    use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;

    let _ = RAW_SINK.try_with(|sink| {
        let Ok(mut sink) = sink.try_borrow_mut() else {
            return;
        };
        let Some(sink) = sink.as_mut() else {
            return;
        };
        if !sink.capturing.load(Ordering::Acquire)
            || (!sink.modifiers.ctrl()
                && !sink.modifiers.alt()
                && !sink.modifiers.shift()
                && !sink.chord_in_progress)
        {
            return;
        }
        for virtual_key in 0x08..=0xFEu16 {
            // SAFETY: GetAsyncKeyState takes a plain virtual-key code.
            let down = unsafe { (GetAsyncKeyState(i32::from(virtual_key)) as u16) & 0x8000 != 0 };
            let tracked = sink.presses.down.contains(&virtual_key);
            if down != tracked {
                handle_sink_key(sink, virtual_key, down);
            }
        }
    });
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
