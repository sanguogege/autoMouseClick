use std::fs;

use super::*;
use crate::test_support::TempDir;

fn english(config: ClickConfig) -> Settings {
    Settings {
        config,
        language: Some("en-US".to_owned()),
    }
}

fn app(config: ClickConfig) -> AutoMouseClick {
    AutoMouseClick::new(english(config))
}

fn report(mode: ScriptMode, completed: u64) -> JobReport {
    JobReport {
        mode,
        completed,
        cancelled: false,
        error: None,
        hold_pressed: false,
        launch_pending: false,
    }
}

fn stopped_report(mode: ScriptMode, completed: u64) -> JobReport {
    let mut report = report(mode, completed);
    report.cancelled = true;
    report
}

fn drain_log_results_after_writes(app: &mut AutoMouseClick, expected: usize) {
    let results = crate::test_support::wait_for_log_results(&app.action_log, expected);
    for result in results {
        match result {
            Ok(()) => app.log_error = None,
            Err(detail) => app.report_log_error(detail),
        }
    }
}

#[test]
fn exiting_while_recording_keeps_the_last_confirmed_hotkey() {
    let dir = TempDir::new("recording");
    let path = dir.join("settings.ini");
    let initial = english(ClickConfig {
        hotkey: Hotkey::F5,
        ..ClickConfig::default()
    });
    initial.save_to(&path).unwrap();

    let mut app = AutoMouseClick::new(Settings::load_from(&path));
    let previous = app.config.hotkey;
    assert_eq!(previous, Hotkey::F5);
    // Selecting Custom replaces the form selection with the transient placeholder.
    app.config.hotkey = Hotkey::RecordCustom;
    app.hotkey_recorder.start(previous);
    assert!(app.persist_to(&path).is_none());

    drop(app);
    let reloaded = Settings::load_from(&path);
    assert_eq!(reloaded.config.hotkey, Hotkey::F5);
}

#[test]
fn failed_saves_are_reported_and_retried_when_settings_change() {
    let _language = crate::test_support::english();
    let dir = TempDir::new("save-retry");
    let good_path = dir.join("settings.ini");
    let bad_path = dir.join("save-fail-dir");
    fs::create_dir_all(&bad_path).unwrap();

    let initial = english(ClickConfig {
        interval: 500,
        ..ClickConfig::default()
    });
    initial.save_to(&good_path).unwrap();
    let mut app = AutoMouseClick::new(Settings::load_from(&good_path));

    app.config.interval = 750;
    app.notify("Earlier error");
    let result = app.persist_to(&bad_path);
    assert!(matches!(result, Some(Err(_))));
    assert_eq!(app.save.last_saved.config.interval, 500);
    assert_eq!(app.notices.len(), 2);
    assert_eq!(
        app.notices.front().map(|notice| notice.message.as_str()),
        Some("Earlier error")
    );
    assert!(
        app.notices
            .iter()
            .any(|notice| notice.message.contains("Could not save settings")),
        "save failure should be shown in the UI: {:?}",
        app.notices
    );
    assert!(app.save.save_error.is_some());
    assert!(app.save.save_retry_at.is_some());

    // Unchanged settings must wait for the retry deadline instead of retrying every frame.
    app.notices.clear();
    assert!(app.persist_to(&bad_path).is_none());
    assert!(app.notices.is_empty());

    // A later setting change retries; a successful save updates the baseline.
    app.config.interval = 1000;
    let result = app.persist_to(&good_path);
    assert!(matches!(result, Some(Ok(()))));
    assert_eq!(app.save.last_saved.config.interval, 1000);
    assert!(app.notices.is_empty());
    assert!(app.save.save_error.is_none());
    assert!(app.save.save_retry_at.is_none());
    assert_eq!(Settings::load_from(&good_path).config.interval, 1000);
}

#[test]
fn trigger_changes_do_not_save_and_first_launch_does_not_write_defaults() {
    let _language = crate::test_support::english();
    let dir = TempDir::new("trigger-save");
    let good_path = dir.join("settings.ini");
    let bad_path = dir.join("save-fail-dir");
    fs::create_dir_all(&bad_path).unwrap();

    let initial = english(ClickConfig {
        interval: 500,
        ..ClickConfig::default()
    });
    initial.save_to(&good_path).unwrap();
    let mut app = AutoMouseClick::new(Settings::load_from(&good_path));

    // Only the non-persisted trigger changes: this must not try to save, even to a bad path.
    app.config.trigger_date = Some(cpui::Date::new(2099, 1, 1).unwrap());
    app.config.trigger_time = Some(cpui::Time::new(1, 2).unwrap());
    assert!(app.persist_to(&bad_path).is_none());
    assert!(app.save.last_save_attempt.is_none());
    assert!(app.notices.is_empty());

    // Settings loaded without a language compare equal after adopting the active language,
    // so a fresh launch does not write just to persist the fallback.
    let mut fresh = AutoMouseClick::new(Settings {
        config: ClickConfig::default(),
        language: None,
    });
    assert!(fresh.persist_to(&bad_path).is_none());
    assert!(fresh.notices.is_empty());
}

#[test]
fn a_failed_save_is_retried_after_reverting_and_changing_back() {
    let _language = crate::test_support::english();
    let dir = TempDir::new("save-revert-retry");
    let good_path = dir.join("settings.ini");
    let bad_path = dir.join("bad");
    fs::create_dir_all(&bad_path).unwrap();

    let initial = english(ClickConfig {
        interval: 500,
        ..ClickConfig::default()
    });
    initial.save_to(&good_path).unwrap();
    let mut app = AutoMouseClick::new(Settings::load_from(&good_path));

    app.config.interval = 750;
    assert!(matches!(app.persist_to(&bad_path), Some(Err(_))));
    assert!(!app.notices.is_empty());

    // Reverting to the saved value does not save and clears the failed-attempt marker.
    app.notices.clear();
    app.config.interval = 500;
    assert!(app.persist_to(&bad_path).is_none());
    assert!(app.save.last_save_attempt.is_none());
    assert!(app.save.save_error.is_none());
    assert!(app.save.save_retry_at.is_none());
    assert!(app.notices.is_empty());

    // Changing back to the same value that failed before now tries again.
    app.config.interval = 750;
    assert!(matches!(app.persist_to(&bad_path), Some(Err(_))));
    assert!(!app.notices.is_empty());
}

#[test]
fn a_failed_save_retries_after_the_backoff_without_another_edit() {
    let _language = crate::test_support::english();
    let dir = TempDir::new("save-auto-retry");
    let bad_path = dir.join("bad");
    fs::create_dir_all(&bad_path).unwrap();

    let mut app = app(ClickConfig {
        interval: 500,
        ..ClickConfig::default()
    });
    app.config.interval = 750;

    assert!(matches!(app.persist_to(&bad_path), Some(Err(_))));
    assert_eq!(app.notices.len(), 1);
    assert!(app.save.save_retry_at.is_some());

    // Before the deadline the unchanged value is not retried.
    app.notices.clear();
    assert!(app.persist_to(&bad_path).is_none());
    assert!(app.notices.is_empty());

    // Once due, the same unchanged value is attempted again without user input. Repeating
    // the same error updates the persistent warning without queueing another toast.
    app.save.save_retry_at = Some(Instant::now());
    assert!(matches!(app.persist_to(&bad_path), Some(Err(_))));
    assert!(app.notices.is_empty());
    assert!(app.save.save_error.is_some());
    assert!(app.save.save_retry_at.is_some_and(|at| at > Instant::now()));
}

#[test]
fn a_failed_save_keeps_only_one_retry_timer_alive() {
    let (wake_sender, wake_receiver) = std::sync::mpsc::channel();
    let waker = Waker::new(move || {
        let _ = wake_sender.send(());
    });
    let mut app = app(ClickConfig::default());
    app.save.save_error = Some("not saved".to_owned());
    app.save.save_retry_at = Some(Instant::now() + Duration::from_millis(40));
    app.ensure_save_retry(&waker);
    assert!(app.save.save_retry_pending.load(Ordering::Acquire));

    // An edit moves the deadline while the first timer is still asleep. The existing timer
    // is reused, so only one wake arrives for it.
    app.save.save_retry_at = Some(Instant::now() + Duration::from_millis(40));
    app.ensure_save_retry(&waker);
    wake_receiver
        .recv_timeout(Duration::from_secs(2))
        .expect("the retry timer should wake the app");
    assert!(!app.save.save_retry_pending.load(Ordering::Acquire));
    std::thread::sleep(Duration::from_millis(120));
    assert!(
        wake_receiver.try_recv().is_err(),
        "a second ensure call must not spawn another timer"
    );

    // The thread clears its flag before waking; the following persist call can arm a new
    // timer for a deadline that has not arrived yet.
    app.save.save_retry_at = Some(Instant::now() + Duration::from_millis(30));
    app.ensure_save_retry(&waker);
    assert!(app.save.save_retry_pending.load(Ordering::Acquire));
    wake_receiver
        .recv_timeout(Duration::from_secs(2))
        .expect("the re-armed timer should wake the app");
    assert!(!app.save.save_retry_pending.load(Ordering::Acquire));

    // A timer that failed to spawn is not attempted again every frame for the same deadline.
    app.save.save_retry_timer_failed = true;
    app.save.save_retry_at = Some(Instant::now() + Duration::from_millis(30));
    app.ensure_save_retry(&waker);
    assert!(!app.save.save_retry_pending.load(Ordering::Acquire));
    assert!(wake_receiver.try_recv().is_err());
    app.save.save_retry_timer_failed = false;

    // Recording pauses saving and therefore must not arm another timer.
    app.hotkey_recorder.start(Hotkey::F2);
    app.save.save_retry_at = Some(Instant::now());
    app.ensure_save_retry(&waker);
    assert!(!app.save.save_retry_pending.load(Ordering::Acquire));
    assert!(wake_receiver.try_recv().is_err());
}

#[test]
fn job_start_lines_include_the_mode_specific_settings() {
    let custom = ClickConfig {
        script_mode: ScriptMode::Custom,
        script_file: "C:\\scripts\\my script.msck".to_owned(),
        trigger_date: Some(cpui::Date::new(2026, 12, 24).unwrap()),
        trigger_time: Some(cpui::Time::new(9, 30).unwrap()),
        ..ClickConfig::default()
    };
    assert_eq!(
        job_start_log_line(&custom),
        "job started mode=custom script=\"C:\\\\scripts\\\\my script.msck\" schedule=\"2026-12-24 09:30\""
    );

    let clicks = ClickConfig {
        script_mode: ScriptMode::LeftClick,
        interval: 250,
        click_count: 10,
        random_jitter: true,
        trigger_date: Some(cpui::Date::new(2026, 12, 24).unwrap()),
        trigger_time: Some(cpui::Time::new(9, 30).unwrap()),
        ..ClickConfig::default()
    };
    assert_eq!(
        job_start_log_line(&clicks),
        "job started mode=left-click interval_ms=250 count=10 jitter=true schedule=\"2026-12-24 09:30\""
    );
}

#[test]
fn completed_and_stopped_jobs_are_logged_and_notified() {
    let _language = crate::test_support::english();
    let dir = TempDir::new("job-log");
    let path = dir.join("actions.log");
    let mut app = app(ClickConfig {
        log: true,
        trigger_date: Some(cpui::Date::new(2026, 12, 24).unwrap()),
        trigger_time: Some(cpui::Time::new(9, 30).unwrap()),
        ..ClickConfig::default()
    });
    app.action_log = action_log::ActionLog::new(path.clone());

    app.log_line(&job_start_log_line(&app.config));
    app.job_logging = true;
    app.handle_report(report(ScriptMode::LeftClick, 3));
    assert_eq!(
        app.notices.front().map(|notice| notice.message.as_str()),
        Some("Task finished: 3 actions completed.")
    );
    assert_eq!(
        app.notices.front().map(|notice| notice.kind),
        Some(notification::NotificationKind::Success)
    );

    app.job_logging = true;
    app.handle_report(stopped_report(ScriptMode::LeftClick, 1));
    assert_eq!(
        app.notices.back().map(|notice| notice.message.as_str()),
        Some("Task stopped after 1 action.")
    );
    assert_eq!(
        app.notices.back().map(|notice| notice.kind),
        Some(notification::NotificationKind::Info)
    );
    assert!(!app.job_logging);

    drain_log_results_after_writes(&mut app, 3);
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("job started mode=left-click interval_ms="));
    assert!(text.contains("job finished completed=3"));
    assert!(text.contains("job stopped completed=1"));
}

#[test]
fn job_notices_use_wording_that_matches_the_mode() {
    let _language = crate::test_support::english();
    let mut app = app(ClickConfig::default());

    app.handle_report(report(ScriptMode::Custom, 4));
    app.handle_report(stopped_report(ScriptMode::Custom, 2));
    app.handle_report(report(ScriptMode::LaunchProgram, 1));
    app.handle_report(stopped_report(ScriptMode::LaunchProgram, 0));
    let mut launch_pending = stopped_report(ScriptMode::LaunchProgram, 0);
    launch_pending.launch_pending = true;
    app.handle_report(launch_pending);
    let mut hold_pressed = stopped_report(ScriptMode::LeftHold, 0);
    hold_pressed.hold_pressed = true;
    app.handle_report(hold_pressed);
    app.handle_report(stopped_report(ScriptMode::LeftHold, 0));

    let messages: Vec<_> = app
        .notices
        .iter()
        .map(|notice| notice.message.as_str())
        .collect();
    assert_eq!(
        messages,
        [
            "Custom script finished after 4 steps.",
            "Custom script stopped after 2 steps.",
            "Program launched.",
            "Program launch stopped before starting.",
            "Stop was requested while Windows was still starting the program; it may still open.",
            "Long press stopped; the mouse button was released.",
            "Long press stopped before the mouse button was pressed.",
        ]
    );
    assert_eq!(
        app.notices
            .iter()
            .map(|notice| notice.kind)
            .collect::<Vec<_>>(),
        [
            notification::NotificationKind::Success,
            notification::NotificationKind::Info,
            notification::NotificationKind::Success,
            notification::NotificationKind::Info,
            notification::NotificationKind::Info,
            notification::NotificationKind::Info,
            notification::NotificationKind::Info,
        ]
    );
}

#[test]
fn repeated_task_result_notices_are_kept_but_errors_are_deduplicated() {
    let _language = crate::test_support::english();
    let mut app = app(ClickConfig::default());
    app.notify_kind(notification::NotificationKind::Success, "Done");
    app.notify_kind(notification::NotificationKind::Success, "Done");
    app.notify_kind(notification::NotificationKind::Info, "Stopped");
    app.notify_kind(notification::NotificationKind::Info, "Stopped");
    app.notify("Failed");
    app.notify("Failed");

    assert_eq!(app.notices.len(), 5);
    assert_eq!(app.notices[0].kind, notification::NotificationKind::Success);
    assert_eq!(app.notices[1].kind, notification::NotificationKind::Success);
    assert_eq!(app.notices[2].kind, notification::NotificationKind::Info);
    assert_eq!(app.notices[3].kind, notification::NotificationKind::Info);
    assert_eq!(app.notices[4].kind, notification::NotificationKind::Error);
}

#[test]
fn a_stopped_job_with_a_release_error_logs_both_outcomes() {
    let _language = crate::test_support::english();
    let dir = TempDir::new("job-stopped-error");
    let path = dir.join("actions.log");
    let mut app = app(ClickConfig::default());
    app.action_log = action_log::ActionLog::new(path.clone());
    app.job_logging = true;
    let mut stopped = stopped_report(ScriptMode::LeftHold, 0);
    stopped.error = Some("release failed".to_owned());
    stopped.hold_pressed = true;
    app.handle_report(stopped);

    assert_eq!(
        app.notices.front().map(|notice| notice.message.as_str()),
        Some("release failed")
    );
    assert_eq!(
        app.notices.front().map(|notice| notice.kind),
        Some(notification::NotificationKind::Error)
    );

    drain_log_results_after_writes(&mut app, 1);
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("job stopped completed=0 error=\"release failed\""));
}

#[test]
fn exiting_with_a_running_job_logs_that_it_stopped() {
    let _language = crate::test_support::english();
    let dir = TempDir::new("job-exit-log");
    let path = dir.join("actions.log");
    let mut app = app(ClickConfig::default());
    app.action_log = action_log::ActionLog::new(path.clone());
    app.automation
        .start(
            &app.config,
            cpui::Waker::new(|| {}),
            Duration::from_secs(3_600),
        )
        .unwrap();
    app.job_logging = true;

    app.finish_active_job();
    drain_log_results_after_writes(&mut app, 1);

    assert!(!app.automation.is_active());
    assert_eq!(
        app.notices.back().map(|notice| notice.message.as_str()),
        Some("Task stopped after 0 actions.")
    );
    assert_eq!(
        app.notices.back().map(|notice| notice.kind),
        Some(notification::NotificationKind::Info)
    );
    let text = fs::read_to_string(&path).unwrap();
    assert!(text.contains("job stopped completed=0"));
}

#[test]
fn a_log_write_failure_is_reported_once() {
    let _language = crate::test_support::english();
    let dir = TempDir::new("bad-log");
    let blocking_file = dir.join("not-a-directory");
    fs::write(&blocking_file, "x").unwrap();

    let mut app = app(ClickConfig::default());
    app.action_log = action_log::ActionLog::new(blocking_file.join("actions.log"));

    app.log_line("first line");
    app.log_line("second line");
    drain_log_results_after_writes(&mut app, 2);
    assert_eq!(
        app.notices.len(),
        1,
        "the same log write failure should only be queued once: {:?}",
        app.notices
    );
    assert!(
        app.notices
            .front()
            .unwrap()
            .message
            .starts_with("Could not write the action log")
    );
}

#[test]
fn every_script_mode_renders_offscreen() {
    let _language = crate::test_support::english();
    let mut target = cpui::Offscreen::new(WINDOW_WIDTH, WINDOW_HEIGHT, 1.0).unwrap();
    let mut ctx = cpui::Context::new(theme::app_theme());
    for mode in crate::config::SCRIPT_MODES {
        let mut app = app(ClickConfig {
            script_mode: mode,
            ..ClickConfig::default()
        });
        // Keep the render pass from touching the OS global hotkey registration.
        app.hotkey_unavailable = true;
        app.hotkey_requested = Some(app.config.hotkey);
        let output = ctx.frame(&mut target, &mut app);
        assert!(output.drawn, "{mode:?} did not draw");
        assert!(!output.quit);
    }
}
