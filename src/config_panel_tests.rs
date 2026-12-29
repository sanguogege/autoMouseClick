use super::*;
use cpui::{Input, Shortcut};

#[test]
fn a_recorded_combo_wins_when_the_same_frame_reports_focus_loss() {
    let _language = crate::test_support::english();
    let previous = Hotkey::F1;
    let captured = crate::test_support::combo(true, true, false, 0x41);
    let mut recorder = HotkeyRecorder::default();
    recorder.start(previous);
    let mut config = ClickConfig {
        hotkey: Hotkey::RecordCustom,
        ..ClickConfig::default()
    };
    let mut notice = None;

    // A global shortcut can move focus away in the same frame that its main key is captured.
    // The captured combination must reach registration so a conflict can be reported and rolled
    // back instead of being cancelled back to the old hotkey without any message.
    let mut input = Input::default();
    input.shortcuts.push(Shortcut::new('a').ctrl().alt());
    let event = recorder.handle_input(&input);
    assert_eq!(event, RecordEvent::Recorded(captured));
    apply_record_event(event, false, &mut recorder, &mut config, &mut notice);

    assert_eq!(config.hotkey, Hotkey::Custom(captured));
    assert!(!recorder.is_recording());
    assert!(notice.is_none());
}

#[test]
fn losing_focus_without_a_captured_combo_cancels_and_restores_the_previous_hotkey() {
    let _language = crate::test_support::english();
    let previous = Hotkey::F5;
    let mut recorder = HotkeyRecorder::default();
    recorder.start(previous);
    let mut config = ClickConfig {
        hotkey: Hotkey::RecordCustom,
        ..ClickConfig::default()
    };
    let mut notice = None;

    apply_record_event(
        RecordEvent::None,
        false,
        &mut recorder,
        &mut config,
        &mut notice,
    );

    assert_eq!(config.hotkey, previous);
    assert!(!recorder.is_recording());
    assert!(notice.is_none());
}
