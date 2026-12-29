use std::fs;

use super::*;
use crate::test_support::TempDir;

fn app(config: ClickConfig) -> AutoMouseClick {
    AutoMouseClick::new(config)
}

fn report(mode: ScriptMode, completed: u64) -> JobReport {
    JobReport {
        mode,
        completed,
        cancelled: false,
        error: None,
        hold_pressed: false,
    }
}

fn stopped_report(mode: ScriptMode, completed: u64) -> JobReport {
    let mut report = report(mode, completed);
    report.cancelled = true;
    report
}

fn take_notice(app: &mut AutoMouseClick) -> (String, notification::NotificationKind) {
    let notice = app
        .pending_notice
        .take()
        .expect("a waiting notice should have been queued");
    (notice.message, notice.kind)
}

#[test]
fn job_notices_use_wording_that_matches_the_mode() {
    let _language = crate::test_support::english();
    let mut app = app(ClickConfig::default());

    app.handle_report(report(ScriptMode::Custom, 4));
    assert_eq!(
        take_notice(&mut app),
        (
            "Custom script finished after 4 steps.".to_owned(),
            notification::NotificationKind::Success
        )
    );

    app.handle_report(stopped_report(ScriptMode::Custom, 2));
    assert_eq!(
        take_notice(&mut app),
        (
            "Custom script stopped after 2 steps.".to_owned(),
            notification::NotificationKind::Info
        )
    );

    let mut hold_pressed = stopped_report(ScriptMode::LeftHold, 0);
    hold_pressed.hold_pressed = true;
    app.handle_report(hold_pressed);
    assert_eq!(
        take_notice(&mut app),
        (
            "Long press stopped; the mouse button was released.".to_owned(),
            notification::NotificationKind::Info
        )
    );

    app.handle_report(stopped_report(ScriptMode::LeftHold, 0));
    assert_eq!(
        take_notice(&mut app),
        (
            "Long press stopped before the mouse button was pressed.".to_owned(),
            notification::NotificationKind::Info
        )
    );
}

#[test]
fn the_latest_waiting_notice_replaces_older_ones() {
    let _language = crate::test_support::english();
    let mut app = app(ClickConfig::default());
    app.notify_kind(notification::NotificationKind::Success, "Done");
    app.notify_kind(notification::NotificationKind::Info, "Stopped");
    app.notify("Failed");

    let (message, kind) = take_notice(&mut app);
    assert_eq!(message, "Failed");
    assert_eq!(kind, notification::NotificationKind::Error);
    assert!(app.pending_notice.is_none());
}

#[test]
fn a_stopped_job_with_a_release_error_is_reported() {
    let _language = crate::test_support::english();
    let mut app = app(ClickConfig::default());
    let mut stopped = stopped_report(ScriptMode::LeftHold, 0);
    stopped.error = Some("release failed".to_owned());
    stopped.hold_pressed = true;
    app.handle_report(stopped);

    assert_eq!(
        take_notice(&mut app),
        (
            "release failed".to_owned(),
            notification::NotificationKind::Error
        )
    );
}

#[test]
fn exiting_with_a_running_job_reports_that_it_stopped() {
    let _language = crate::test_support::english();
    let dir = TempDir::new("job-exit");
    let path = dir.join("wait.msck");
    fs::write(&path, "delay 3600000\n").unwrap();
    let mut app = app(ClickConfig {
        script_mode: ScriptMode::Custom,
        script_file: path.to_string_lossy().into_owned(),
        ..ClickConfig::default()
    });
    app.automation
        .start(&app.config, cpui::Waker::new(|| {}))
        .unwrap();

    app.finish_active_job();

    assert!(!app.automation.is_active());
    assert_eq!(
        take_notice(&mut app),
        (
            "Custom script stopped after 0 steps.".to_owned(),
            notification::NotificationKind::Info
        )
    );
}

#[test]
fn a_hotkey_press_for_a_finished_job_stops_instead_of_starting_again() {
    let _language = crate::test_support::english();
    let dir = TempDir::new("job-hotkey-finish");
    let path = dir.join("finish.msck");
    fs::write(&path, "delay 0\n").unwrap();
    let mut app = app(ClickConfig {
        script_mode: ScriptMode::Custom,
        script_file: path.to_string_lossy().into_owned(),
        ..ClickConfig::default()
    });
    // Keep `process_runtime_events` from registering a real global hotkey for this test.
    app.hotkey_unavailable = true;
    app.hotkey_requested = Some(app.config.hotkey);
    app.automation
        .start(&app.config, Waker::new(|| {}))
        .unwrap();

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !app.automation.worker_finished() {
        assert!(
            std::time::Instant::now() < deadline,
            "worker did not finish"
        );
        std::thread::yield_now();
    }

    // The UI still shows Stop because the completion report has not been collected yet. A
    // press arriving in that window must stop/no-op instead of starting a second job.
    app.process_runtime_events(Waker::new(|| {}), 1);

    assert!(
        !app.automation.is_active(),
        "a press made while the UI showed Stop must not start another job"
    );
    let (message, kind) = take_notice(&mut app);
    assert_eq!(kind, notification::NotificationKind::Success);
    assert!(message.contains("Custom script finished"), "{message}");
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

#[cfg(windows)]
#[test]
fn hotkey_conflict_restores_the_previous_key_and_queues_an_error_notice() {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey, UnregisterHotKey,
    };

    let _language = crate::test_support::english();
    let occupied = crate::test_support::combo(true, true, true, 0x86); // F23
    let previous = crate::test_support::combo(true, true, true, 0x87); // F24

    let (ready_sender, ready) = std::sync::mpsc::channel();
    let (release_sender, release) = std::sync::mpsc::channel::<()>();
    let blocker = std::thread::spawn(move || {
        let modifiers = MOD_NOREPEAT | MOD_CONTROL | MOD_ALT | MOD_SHIFT;
        let registered =
            unsafe { RegisterHotKey(None, 0x233, modifiers, u32::from(occupied.virtual_key)) };
        let _ = ready_sender.send(registered.is_ok());
        if registered.is_ok() {
            let _ = release.recv();
            unsafe {
                let _ = UnregisterHotKey(None, 0x233);
            }
        }
    });
    // Another program may already own one of these test combinations; the test proves nothing
    // in that environment, so skip it rather than fail an unrelated run.
    if !ready.recv().unwrap_or(false) {
        let _ = blocker.join();
        return;
    }
    let _ = UnregisterHotKey; // silence unused import if cfg differs

    let mut app = app(ClickConfig {
        hotkey: Hotkey::Custom(previous),
        ..ClickConfig::default()
    });
    let waker = Waker::new(|| {});
    app.sync_hotkey(waker.clone());
    if app.hotkey_working != Some(Hotkey::Custom(previous)) {
        let _ = release_sender.send(());
        let _ = blocker.join();
        return;
    }
    assert_eq!(app.config.hotkey, Hotkey::Custom(previous));
    assert_eq!(app.hotkey_working, Some(Hotkey::Custom(previous)));
    assert!(!app.hotkey_unavailable);

    app.config.hotkey = Hotkey::Custom(occupied);
    app.sync_hotkey(waker);

    assert_eq!(app.config.hotkey, Hotkey::Custom(previous));
    assert!(!app.hotkey_unavailable);
    let notice = app
        .pending_notice
        .as_ref()
        .map(|notice| notice.message.as_str());
    assert!(
        notice.is_some_and(|message| message.contains("already in use")),
        "the queued error must explain that the hotkey is occupied: {notice:?}"
    );
    assert!(
        notice.is_some_and(|message| message.contains("has been restored")),
        "the queued error must also explain the rollback: {notice:?}"
    );

    let _ = release_sender.send(());
    let _ = blocker.join();
}
