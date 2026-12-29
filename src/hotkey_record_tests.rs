use super::*;
use crate::test_support::combo;
use cpui::Shortcut;

fn press(shortcuts: &[Shortcut]) -> Input {
    let mut input = Input::default();
    input.shortcuts.extend_from_slice(shortcuts);
    input
}

fn raw_key(virtual_key: u16, ctrl: bool, alt: bool, shift: bool) -> RawKeyEvent {
    RawKeyEvent {
        virtual_key,
        ctrl,
        alt,
        shift,
    }
}

#[cfg(windows)]
fn capture_class_exists(class_name: &[u16]) -> bool {
    use windows::Win32::Foundation::HINSTANCE;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{GetClassInfoExW, WNDCLASSEXW};

    let mut info = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        ..Default::default()
    };
    let Ok(module) = (unsafe { GetModuleHandleW(None) }) else {
        return false;
    };
    unsafe {
        GetClassInfoExW(
            Some(HINSTANCE(module.0)),
            windows::core::PCWSTR(class_name.as_ptr()),
            &mut info,
        )
    }
    .is_ok()
}

fn recorder_with_raw_channel() -> (HotkeyRecorder, mpsc::Sender<RawKeyEvent>) {
    let mut recorder = HotkeyRecorder::default();
    recorder.start(Hotkey::F1);
    let (sender, receiver) = mpsc::channel();
    recorder.key_events = Some(receiver);
    (recorder, sender)
}

#[test]
fn captures_a_modified_letter_as_a_custom_combo_and_formats_it() {
    let mut recorder = HotkeyRecorder::default();
    recorder.start(Hotkey::F1);
    let input = press(&[Shortcut::new('k').ctrl().alt()]);

    let event = recorder.handle_input(&input);
    assert_eq!(event, RecordEvent::Recorded(combo(true, true, false, 0x4B)));
    let RecordEvent::Recorded(captured) = event else {
        unreachable!();
    };
    assert_eq!(captured.to_string(), "Ctrl+Alt+K");
    assert!(!recorder.is_recording());

    let shift = combo(false, true, true, 0x31);
    assert_eq!(shift.to_string(), "Alt+Shift+1");
}

#[test]
fn captures_named_keys_such_as_function_keys() {
    let mut recorder = HotkeyRecorder::default();
    recorder.start(Hotkey::F1);
    let input = press(&[Shortcut::new(Key::F8).ctrl().shift()]);

    assert_eq!(
        recorder.handle_input(&input),
        RecordEvent::Recorded(combo(true, false, true, 0x77))
    );
}

#[test]
fn a_plain_key_asks_for_a_modifier_and_keeps_recording() {
    let mut recorder = HotkeyRecorder::default();
    recorder.start(Hotkey::F1);
    let input = press(&[Shortcut::new('k')]);

    assert_eq!(recorder.handle_input(&input), RecordEvent::NeedsModifier);
    assert_eq!(recorder.hint(), RecorderHint::NeedsModifier);
    assert!(recorder.is_recording());

    let input = press(&[Shortcut::new('k').ctrl()]);
    assert_eq!(
        recorder.handle_input(&input),
        RecordEvent::Recorded(combo(true, false, false, 0x4B))
    );
}

#[test]
fn escape_cancels_and_returns_the_selection_to_restore() {
    let previous = Hotkey::Custom(combo(true, false, false, 0x41));
    let mut recorder = HotkeyRecorder::default();
    recorder.start(previous);

    let event = recorder.handle_input(&press(&[Shortcut::new(Key::Escape)]));
    assert_eq!(event, RecordEvent::Cancelled(previous));
    assert!(!recorder.is_recording());
    assert_eq!(recorder.hint(), RecorderHint::None);
}

#[test]
fn cancel_restores_the_previous_selection_and_stops_recording() {
    let previous = Hotkey::Custom(combo(true, false, false, 0x41));
    let mut recorder = HotkeyRecorder::default();
    recorder.start(previous);
    assert_eq!(recorder.cancel(), Some(previous));
    assert!(!recorder.is_recording());
    assert_eq!(recorder.hint(), RecorderHint::None);
    assert_eq!(recorder.cancel(), None);
}

#[test]
fn shift_only_combinations_keep_recording_and_ask_for_ctrl_or_alt() {
    let (mut recorder, sender) = recorder_with_raw_channel();
    let input = press(&[Shortcut::new('K').shift()]);
    assert_eq!(recorder.handle_input(&input), RecordEvent::NeedsModifier);
    assert_eq!(recorder.hint(), RecorderHint::NeedsModifier);
    assert!(recorder.is_recording());

    sender.send(raw_key(0x4B, false, false, true)).unwrap();
    assert_eq!(
        recorder.handle_input(&Input::default()),
        RecordEvent::NeedsModifier
    );
    assert!(recorder.is_recording());
}

#[test]
fn raw_unsupported_main_keys_keep_recording() {
    let (mut recorder, sender) = recorder_with_raw_channel();
    sender.send(raw_key(0x10, true, false, false)).unwrap(); // Shift as a main key
    assert_eq!(
        recorder.handle_input(&Input::default()),
        RecordEvent::UnsupportedKey
    );
    assert_eq!(recorder.hint(), RecorderHint::UnsupportedKey);
    assert!(recorder.is_recording());

    // Numpad 5 is a real main key the hook reports, but it cannot be a hotkey's main key.
    sender.send(raw_key(0x65, true, false, false)).unwrap();
    assert_eq!(
        recorder.handle_input(&Input::default()),
        RecordEvent::UnsupportedKey
    );
    assert!(recorder.is_recording());
}

#[test]
fn input_is_ignored_when_the_recorder_is_idle() {
    let mut recorder = HotkeyRecorder::default();
    let input = press(&[Shortcut::new('k').ctrl()]);
    assert_eq!(recorder.handle_input(&input), RecordEvent::None);
    assert_eq!(recorder.hint(), RecorderHint::None);
}

#[test]
fn raw_key_state_captures_ctrl_alt_even_with_empty_cpui_input() {
    let (mut recorder, sender) = recorder_with_raw_channel();
    sender.send(raw_key(0x4B, true, true, false)).unwrap();

    // This is the situation reproduced with a real Ctrl+Alt+K press: the capture sees it,
    // while CPUI's Input has no shortcut and no text.
    let event = recorder.handle_input(&Input::default());
    assert_eq!(event, RecordEvent::Recorded(combo(true, true, false, 0x4B)));
    assert!(!recorder.is_recording());
}

#[test]
fn raw_plain_key_keeps_recording_and_raw_escape_cancels() {
    let (mut recorder, sender) = recorder_with_raw_channel();

    sender.send(raw_key(0x4B, false, false, false)).unwrap();
    assert_eq!(
        recorder.handle_input(&Input::default()),
        RecordEvent::NeedsModifier
    );
    assert!(recorder.is_recording());

    sender
        .send(raw_key(VK_ESCAPE, false, false, false))
        .unwrap();
    assert_eq!(
        recorder.handle_input(&Input::default()),
        RecordEvent::Cancelled(Hotkey::F1)
    );
    assert!(!recorder.is_recording());
}

#[cfg(windows)]
#[test]
fn key_capture_watches_main_keys_but_never_modifier_keys() {
    assert!(is_reportable_virtual_key(0x4B)); // K
    assert!(is_reportable_virtual_key(VK_ESCAPE));
    // Unsupported keys must still be reported so the UI can say they are not supported.
    assert!(is_reportable_virtual_key(0x2C)); // PrintScreen
    assert!(is_reportable_virtual_key(0x65)); // Numpad 5
    for modifier in [0x10, 0x11, 0x12, 0x5B, 0x5C] {
        assert!(!is_reportable_virtual_key(modifier));
    }
}

#[cfg(windows)]
#[test]
fn modifiers_held_at_start_are_cleared_by_their_physical_key_up() {
    // Nothing but the physical left Ctrl was down when the hook was installed. The old
    // snapshot also seeded the generic Ctrl flag, which the side-specific key-up never
    // cleared, so Ctrl stayed logically held for the rest of the recording.
    let mut modifiers = ModifierState::from_query(|virtual_key| virtual_key == 0xA2);
    assert!(modifiers.ctrl());
    assert!(!modifiers.alt() && !modifiers.shift());

    modifiers.update(0xA2, false); // VK_LCONTROL key-up from the hook
    assert!(!modifiers.ctrl());
}

#[cfg(windows)]
#[test]
fn every_seeded_modifier_is_cleared_when_all_of_its_physical_keys_are_released() {
    let mut modifiers = ModifierState::from_query(|_| true);
    assert!(modifiers.ctrl() && modifiers.alt() && modifiers.shift());
    for key in [0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5] {
        modifiers.update(key, false);
    }
    assert!(!modifiers.ctrl() && !modifiers.alt() && !modifiers.shift());
}

#[cfg(windows)]
#[test]
fn auto_repeat_of_a_key_held_before_recording_is_not_treated_as_a_new_press() {
    let mut presses = PressTracker::new(HashSet::from([0xA2])); // left Ctrl held before start

    // Auto-repeat while recording: not a new press. The key was already held before capture
    // started, so it is not remembered as captured by this recording.
    assert_eq!(presses.press(0xA2, true), (false, true));
    // Once recording ends the held key's repeats are forwarded again, keeping the stream
    // balanced for the window that saw the original key-down.
    assert_eq!(presses.press(0xA2, false), (false, false));
    assert!(!presses.release(0xA2));

    // A key pressed while recording is captured: repeats and the key-up pair with it.
    assert_eq!(presses.press(0x4B, true), (true, true));
    assert_eq!(presses.press(0x4B, true), (false, true));
    assert!(presses.release(0x4B));
}

#[cfg(windows)]
#[test]
fn repeats_of_a_key_captured_while_recording_stay_marked_after_recording_ends() {
    let mut presses = PressTracker::default();
    assert_eq!(presses.press(0x4B, true), (true, true));
    // The recording has ended but the key is still physically held.
    assert_eq!(presses.press(0x4B, false), (false, true));
    assert!(presses.release(0x4B));
    assert_eq!(presses.press(0x4B, false), (true, false));
}

#[cfg(windows)]
#[test]
fn capture_thread_installs_raw_input_and_stops_on_request() {
    let mut recorder = HotkeyRecorder::default();
    recorder
        .start_with_capture(Hotkey::F1, Waker::new(|| {}))
        .unwrap();
    assert!(recorder.is_recording());
    assert!(recorder.capture.is_some());
    let capture = recorder.capture.as_ref().unwrap();
    let capturing = Arc::clone(&capture.capturing);
    let window = Arc::clone(&capture.window);
    let class_name: Vec<u16> = format!(
        "autoMouseClickHotkeyCapture_{}_{}_{}\0",
        std::process::id(),
        capture.worker.thread_id,
        CAPTURE_CLASS_SEQUENCE.load(Ordering::Relaxed) - 1
    )
    .encode_utf16()
    .collect();
    assert!(capturing.load(Ordering::Acquire));
    assert_ne!(window.load(Ordering::Acquire), 0);
    assert!(
        capture_class_exists(&class_name),
        "the capture window class should exist while recording"
    );

    // Cancelling finishes the recording, disables the hook immediately and joins the thread.
    assert_eq!(recorder.cancel(), Some(Hotkey::F1));
    assert!(!recorder.is_recording());
    assert!(recorder.capture.is_none());
    assert!(!capturing.load(Ordering::Acquire));
    assert_eq!(window.load(Ordering::Acquire), 0);

    // The window class must not outlive the recording either.
    assert!(
        !capture_class_exists(&class_name),
        "the capture window class was not unregistered"
    );
}

#[cfg(windows)]
#[test]
fn modifier_state_follows_keydown_and_keyup_events() {
    let mut modifiers = ModifierState::default();
    modifiers.update(0xA2, true); // left Ctrl
    modifiers.update(0xA4, true); // left Alt
    assert!(modifiers.ctrl() && modifiers.alt() && !modifiers.shift());

    // Releasing a modifier does not clear another one.
    modifiers.update(0xA2, false);
    assert!(!modifiers.ctrl() && modifiers.alt());
    modifiers.update(0xA4, false);
    assert!(!modifiers.alt());

    // Generic and right-side codes are tracked too.
    modifiers.update(0x11, true);
    modifiers.update(0xA1, true);
    assert!(modifiers.ctrl() && modifiers.shift());
    modifiers.update(0x11, false);
    modifiers.update(0xA1, false);
    assert!(!modifiers.ctrl() && !modifiers.shift());
}

#[cfg(windows)]
#[test]
fn a_chord_started_in_the_window_is_captured_after_a_shortcut_moves_focus_away() {
    let mut chord = false;
    let mut modifiers = ModifierState::default();

    modifiers.update(0xA2, true); // Ctrl pressed while our window is focused
    assert!(update_chord_and_capture(
        &mut chord, 0xA2, true, true, true, modifiers
    ));
    assert!(chord);

    modifiers.update(0xA4, true); // Alt pressed while our window is still focused
    assert!(update_chord_and_capture(
        &mut chord, 0xA4, true, true, true, modifiers
    ));

    // Handling Ctrl+Alt+A in another app moves focus away before A reaches this hook. The chord
    // still belongs to the recording, so A is captured instead of silently cancelling it.
    modifiers.update(0x41, true);
    assert!(update_chord_and_capture(
        &mut chord, 0x41, true, true, false, modifiers
    ));

    // Releasing all modifiers clears the chord even if recording is still unwinding.
    for key in [0x41, 0xA2, 0xA4] {
        modifiers.update(key, false);
        let _ = update_chord_and_capture(&mut chord, key, false, true, false, modifiers);
    }
    assert!(!chord);
}

#[cfg(windows)]
#[test]
fn a_key_pressed_only_after_focus_moved_away_is_not_captured() {
    let mut chord = false;
    let mut modifiers = ModifierState::default();

    // The user clicked another application without starting a chord here, then typed there.
    modifiers.update(0xA2, true);
    assert!(!update_chord_and_capture(
        &mut chord, 0xA2, true, true, false, modifiers
    ));
    modifiers.update(0x4B, true);
    assert!(!update_chord_and_capture(
        &mut chord, 0x4B, true, true, false, modifiers
    ));
    assert!(!chord);

    // Once recording is over, even an old chord state cannot capture anything.
    chord = true;
    assert!(!update_chord_and_capture(
        &mut chord, 0x4B, true, false, true, modifiers
    ));
    assert!(!chord);
}

#[cfg(windows)]
#[test]
fn a_capture_thread_that_exited_reports_an_interruption() {
    let previous = Hotkey::F1;
    let mut recorder = HotkeyRecorder::default();
    recorder.start(previous);
    let thread = thread::spawn(|| {});
    while !thread.is_finished() {
        thread::yield_now();
    }
    recorder.capture = Some(CaptureThread {
        worker: WorkerThread {
            thread_id: 0,
            running: Arc::new(AtomicBool::new(false)),
            thread: Some(thread),
        },
        capturing: Arc::new(AtomicBool::new(false)),
        window: Arc::new(AtomicUsize::new(0)),
    });

    let event = recorder.handle_input(&Input::default());
    assert!(matches!(
        event,
        RecordEvent::Interrupted(hotkey, _) if hotkey == previous
    ));
    assert!(!recorder.is_recording());
    assert!(recorder.capture.is_none());
}

#[cfg(windows)]
#[test]
fn an_unmappable_character_keeps_recording_and_reports_the_problem() {
    let mut recorder = HotkeyRecorder::default();
    recorder.start(Hotkey::F1);
    let input = press(&[Shortcut::new('\u{00E9}').ctrl()]);

    assert_eq!(recorder.handle_input(&input), RecordEvent::UnsupportedKey);
    assert_eq!(recorder.hint(), RecorderHint::UnsupportedKey);
    assert!(recorder.is_recording());
}

#[test]
fn modifiers_are_recorded_independently_of_the_main_key() {
    let mut recorder = HotkeyRecorder::default();
    recorder.start(Hotkey::F1);
    let all = press(&[Shortcut::new('a').ctrl().alt().shift()]);
    assert_eq!(
        recorder.handle_input(&all),
        RecordEvent::Recorded(combo(true, true, true, 0x41))
    );
    assert_eq!(
        combo(true, true, true, 0x41).to_string(),
        "Ctrl+Alt+Shift+A"
    );
}

#[test]
fn preset_hotkeys_resolve_to_their_virtual_keys() {
    assert_eq!(
        Hotkey::F1.key_combo(),
        Some(combo(false, false, false, 0x70))
    );
    assert_eq!(
        Hotkey::End.key_combo(),
        Some(combo(false, false, false, 0x23))
    );
    assert_eq!(Hotkey::RecordCustom.key_combo(), None);
    let custom = combo(true, false, false, 0x4B);
    assert_eq!(Hotkey::Custom(custom).key_combo(), Some(custom));
}
