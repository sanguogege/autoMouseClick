use super::*;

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
fn hotkeys_are_recovered_from_their_registered_combination() {
    let f5 = Hotkey::F5.key_combo();
    assert_eq!(Hotkey::from_combo(f5), Some(Hotkey::F5));

    let modified = crate::test_support::combo(true, false, false, 0x74);
    assert_eq!(Hotkey::from_combo(modified), None);

    // F12 is reserved by Windows and cannot be registered as a global hotkey.
    assert_eq!(
        Hotkey::from_combo(crate::test_support::combo(false, false, false, 0x7B)),
        None
    );
}
