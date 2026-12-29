use super::*;
use crate::test_support::combo;

#[test]
fn defaults_match_the_mockup() {
    let config = ClickConfig::default();

    assert_eq!(config.interval, 500);
    assert_eq!(config.script_mode, ScriptMode::LeftClick);
    assert_eq!(config.click_count, 1000);
    assert_eq!(config.hotkey, Hotkey::F1);
    assert!(config.random_jitter);
    assert!(config.script_file.is_empty());
    assert_eq!(config.target_field(), TargetField::Count);
    assert_eq!(config.target_label_key(), "click-count");
    assert!(config.uses_timing());
}

#[test]
fn start_button_follows_the_selected_hotkey() {
    let _language = crate::test_support::set("zh-CN");

    let mut config = ClickConfig::default();
    assert_eq!(config.start_button_label_when(true), "开始 (F1)");
    assert_eq!(config.start_button_label_when(false), "开始");

    config.hotkey = Hotkey::F2;
    assert_eq!(config.start_button_label_when(true), "开始 (F2)");
    assert_eq!(config.stop_button_label_when(true), "停止 (F2)");
    assert_eq!(config.stop_button_label_when(false), "停止");

    assert!(cpui::i18n::set_language("en-US"));
    assert_eq!(config.start_button_label_when(true), "Start (F2)");
    assert_eq!(config.stop_button_label_when(true), "Stop (F2)");
    assert_eq!(config.start_button_label_when(false), "Start");
    assert_eq!(config.stop_button_label_when(false), "Stop");

    let custom = combo(true, true, false, 0x4B);
    config.hotkey = Hotkey::Custom(custom);
    assert_eq!(config.start_button_label_when(true), "Start (Ctrl+Alt+K)");
    assert_eq!(config.stop_button_label_when(true), "Stop (Ctrl+Alt+K)");
    assert_eq!(t!("hotkey-custom").to_string(), "Custom");

    assert!(cpui::i18n::set_language("zh-CN"));
    assert_eq!(config.start_button_label_when(true), "开始 (Ctrl+Alt+K)");
    assert_eq!(config.stop_button_label_when(true), "停止 (Ctrl+Alt+K)");
    assert_eq!(t!("hotkey-custom").to_string(), "自定义");
}

#[test]
fn target_field_follows_the_script_mode() {
    let custom = ClickConfig {
        script_mode: ScriptMode::Custom,
        ..ClickConfig::default()
    };
    assert_eq!(custom.target_field(), TargetField::ScriptFile);
    assert_eq!(custom.target_label_key(), "script-file");
    assert!(!custom.uses_timing());

    let right_click = ClickConfig {
        script_mode: ScriptMode::RightClick,
        ..ClickConfig::default()
    };
    assert_eq!(right_click.target_field(), TargetField::Count);
    assert_eq!(right_click.target_label_key(), "click-count");
    assert!(right_click.uses_timing());

    for mode in [ScriptMode::LeftHold, ScriptMode::RightHold] {
        let hold = ClickConfig {
            script_mode: mode,
            ..ClickConfig::default()
        };
        assert_eq!(hold.target_field(), TargetField::HoldInfo);
        assert_eq!(hold.target_label_key(), "hold-behavior");
        assert!(!hold.uses_timing());
    }
}

#[test]
fn custom_hotkeys_require_ctrl_or_alt_and_a_supported_main_key() {
    assert!(combo(true, false, true, 0x4B).is_valid());
    assert!(combo(false, true, false, 0x7B).is_valid());

    for invalid in [
        combo(false, false, false, 0x41), // bare letter
        combo(false, false, true, 0x41),  // Shift-only letter
        combo(true, false, false, 0x10),  // modifier as the main key
        combo(true, false, false, 0x1B),  // Escape is reserved for cancelling recording
        combo(true, false, false, 0xFF),  // unsupported virtual key
        combo(true, false, false, 0),     // missing key
    ] {
        assert!(!invalid.is_valid(), "{invalid:?}");
    }
}

#[test]
fn hotkeys_are_recovered_from_their_registered_combination() {
    let f5 = Hotkey::F5.key_combo().unwrap();
    assert_eq!(Hotkey::from_combo(f5), Hotkey::F5);

    let custom = combo(true, true, false, 0x4B);
    assert_eq!(Hotkey::from_combo(custom), Hotkey::Custom(custom));
}
