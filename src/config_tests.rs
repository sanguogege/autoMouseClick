use super::*;
use crate::test_support::{TempDir, combo};

#[test]
fn defaults_match_the_mockup() {
    let now = LocalNow {
        year: 2026,
        month: 12,
        day: 24,
        hour: 4,
        minute: 57,
        second: 0,
        millis: 0,
    };
    let config = ClickConfig::defaults_with_now(Some(now));

    assert_eq!(config.interval, 500);
    assert_eq!(config.script_mode, ScriptMode::LeftClick);
    assert_eq!(config.trigger_date, Date::new(2026, 12, 24));
    assert_eq!(config.trigger_time, Time::new(4, 57));
    assert_eq!(config.click_count, 1000);
    assert_eq!(config.hotkey, Hotkey::F1);
    assert!(config.random_jitter);
    assert!(!config.log);
    assert!(config.program_path.is_empty());
    assert!(config.script_file.is_empty());
    assert_eq!(config.target_field(), TargetField::Count);
    assert_eq!(config.target_label_key(), "click-count");
    assert!(config.uses_timing());
}

#[test]
fn default_trigger_is_the_launch_time() {
    #[cfg(windows)]
    {
        let before = crate::clock::local_now().expect("local time on Windows");
        let config = ClickConfig::default();
        let after = crate::clock::local_now().expect("local time on Windows");
        let trigger = (config.trigger_date, config.trigger_time);
        // Allow the minute to roll over between reading the clock and building defaults.
        let matched = [before, after].iter().any(|now| {
            trigger
                == (
                    Date::new(now.year, now.month, now.day),
                    Time::new(now.hour, now.minute),
                )
        });
        assert!(matched, "trigger {trigger:?} was not the launch time");
    }
    #[cfg(not(windows))]
    {
        let config = ClickConfig::default();
        assert_eq!(config.trigger_date, None);
        assert_eq!(config.trigger_time, None);
    }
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
    let launch = ClickConfig {
        script_mode: ScriptMode::LaunchProgram,
        ..ClickConfig::default()
    };
    assert_eq!(launch.target_field(), TargetField::ProgramPath);
    assert_eq!(launch.target_label_key(), "program-path");
    assert!(!launch.uses_timing());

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
fn settings_round_trip_through_a_file() {
    let dir = TempDir::new("settings-round-trip");
    let path = dir.join("settings.ini");
    let custom = combo(true, false, true, 0x4B);
    let settings = Settings {
        config: ClickConfig {
            interval: 250,
            script_mode: ScriptMode::Custom,
            trigger_date: Some(Date::new(2099, 1, 1).unwrap()),
            trigger_time: Some(Time::new(1, 2).unwrap()),
            click_count: 42,
            program_path: "C:\\Program Files\\app.exe".to_owned(),
            script_file: "C:\\scripts\\a=b\\test.msck".to_owned(),
            hotkey: Hotkey::Custom(custom),
            random_jitter: false,
            log: true,
        },
        language: Some("zh-CN".to_owned()),
    };

    settings.save_to(&path).unwrap();
    let loaded = Settings::load_from(&path);

    assert_eq!(loaded.config.interval, 250);
    assert_eq!(loaded.config.script_mode, ScriptMode::Custom);
    assert_eq!(loaded.config.click_count, 42);
    assert_eq!(loaded.config.program_path, "C:\\Program Files\\app.exe");
    assert_eq!(loaded.config.script_file, "C:\\scripts\\a=b\\test.msck");
    assert_eq!(loaded.config.hotkey, Hotkey::Custom(custom));
    assert!(!loaded.config.random_jitter);
    assert!(loaded.config.log);
    assert_eq!(loaded.language.as_deref(), Some("zh-CN"));
    // The trigger is not persisted; it starts at this launch's time instead.
    assert_ne!(
        loaded.config.trigger_date,
        Some(Date::new(2099, 1, 1).unwrap())
    );
}

#[test]
fn settings_ignore_invalid_entries() {
    let dir = TempDir::new("settings-invalid");
    let path = dir.join("settings.ini");
    fs::write(
        &path,
        "interval=0\nscript_mode=nope\nhotkey=Custom:2:0:0:65\nunknown=1\n",
    )
    .unwrap();
    let loaded = Settings::load_from(&path);

    let defaults = ClickConfig::default();
    assert_eq!(loaded.config.interval, defaults.interval);
    assert_eq!(loaded.config.script_mode, defaults.script_mode);
    assert_eq!(loaded.config.hotkey, defaults.hotkey);
}

#[test]
fn settings_accept_a_utf8_bom_on_the_first_line() {
    let dir = TempDir::new("settings-bom");
    let path = dir.join("settings.ini");
    fs::write(&path, "\u{feff}interval=321\nlog=true\n").unwrap();
    let loaded = Settings::load_from(&path);

    assert_eq!(loaded.config.interval, 321);
    assert!(loaded.config.log);
}

#[test]
fn custom_hotkeys_require_ctrl_or_alt_and_a_supported_main_key() {
    let valid = combo(true, false, true, 0x4B);
    assert_eq!(parse_hotkey("Custom:1:0:1:75"), Some(Hotkey::Custom(valid)));
    assert_eq!(
        parse_hotkey("Custom:0:1:0:123"),
        Some(Hotkey::Custom(combo(false, true, false, 0x7B)))
    );

    for invalid in [
        "Custom:0:0:0:65",  // bare letter
        "Custom:0:0:1:65",  // Shift-only letter
        "Custom:1:0:0:16",  // modifier as the main key
        "Custom:1:0:0:27",  // Escape is reserved for cancelling recording
        "Custom:1:0:0:255", // unsupported virtual key
        "Custom:1:0:0:0",   // missing key
    ] {
        assert_eq!(parse_hotkey(invalid), None, "{invalid}");
    }
}

#[test]
fn hotkeys_are_recovered_from_their_registered_combination() {
    let f5 = Hotkey::F5.key_combo().unwrap();
    assert_eq!(Hotkey::from_combo(f5), Hotkey::F5);

    let custom = combo(true, true, false, 0x4B);
    assert_eq!(Hotkey::from_combo(custom), Hotkey::Custom(custom));
}

#[test]
fn persistence_comparison_ignores_the_trigger_fields() {
    let mut settings = Settings {
        config: ClickConfig::default(),
        language: Some("en-US".to_owned()),
    };
    let original = settings.clone();
    settings.config.trigger_date = Some(Date::new(2099, 1, 1).unwrap());
    settings.config.trigger_time = Some(Time::new(1, 2).unwrap());
    assert!(original.matches_persisted(&settings.config, settings.language.as_deref()));

    settings.config.interval += 1;
    assert!(!original.matches_persisted(&settings.config, settings.language.as_deref()));
}
