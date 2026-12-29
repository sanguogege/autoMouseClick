use std::cell::Cell;

use super::*;
use crate::test_support::TempDir;

#[derive(Default)]
struct FakeBackend {
    press_attempts: Cell<u32>,
    release_attempts: Cell<u32>,
    wheel_attempts: Cell<u32>,
    move_attempts: Cell<u32>,
    launch_attempts: Cell<u32>,
    left_down: Cell<bool>,
    right_down: Cell<bool>,
    fail_press: Cell<bool>,
    fail_releases_remaining: Cell<u32>,
    press_notify: Option<Sender<()>>,
}

impl FakeBackend {
    fn button(&self, button: MouseButton) -> &Cell<bool> {
        match button {
            MouseButton::Left => &self.left_down,
            MouseButton::Right => &self.right_down,
        }
    }

    fn is_stuck(&self) -> bool {
        self.left_down.get() || self.right_down.get()
    }

    fn total_actions(&self) -> u32 {
        self.press_attempts.get()
            + self.release_attempts.get()
            + self.wheel_attempts.get()
            + self.move_attempts.get()
            + self.launch_attempts.get()
    }
}

impl Backend for FakeBackend {
    fn press(&self, button: MouseButton) -> Result<(), String> {
        self.press_attempts.set(self.press_attempts.get() + 1);
        if self.fail_press.get() {
            return Err("fake press failure".to_owned());
        }
        self.button(button).set(true);
        if let Some(notify) = &self.press_notify {
            let _ = notify.send(());
        }
        Ok(())
    }

    fn release(&self, button: MouseButton) -> Result<(), String> {
        self.release_attempts.set(self.release_attempts.get() + 1);
        let remaining = self.fail_releases_remaining.get();
        if remaining > 0 {
            self.fail_releases_remaining.set(remaining - 1);
            return Err("fake release failure".to_owned());
        }
        self.button(button).set(false);
        Ok(())
    }

    fn wheel(&self, _delta: i32) -> Result<(), String> {
        self.wheel_attempts.set(self.wheel_attempts.get() + 1);
        Ok(())
    }

    fn move_to(&self, _x: i32, _y: i32) -> Result<(), String> {
        self.move_attempts.set(self.move_attempts.get() + 1);
        Ok(())
    }

    fn launch_program(&self, _path: &str, _cancel: &Receiver<()>) -> LaunchOutcome {
        self.launch_attempts.set(self.launch_attempts.get() + 1);
        LaunchOutcome::Started
    }
}

fn task_with(mode: ScriptMode, interval: Duration, count: u32, random_jitter: bool) -> ClickTask {
    ClickTask {
        mode,
        interval,
        count,
        random_jitter,
        schedule: None,
        program_path: "C:\\Windows\\notepad.exe".to_owned(),
        script: Some(
            Script::parse("move 10 20\nleft_click\nscroll_up 1\nleft_down\nleft_up").unwrap(),
        ),
        start_delay: Duration::ZERO,
    }
}

fn task(mode: ScriptMode) -> ClickTask {
    task_with(mode, Duration::from_millis(500), 5, false)
}

fn local_now_at(year: i32, month: u8, day: u8, hour: u8, minute: u8) -> LocalNow {
    LocalNow {
        year,
        month,
        day,
        hour,
        minute,
        second: 0,
        millis: 0,
    }
}

#[test]
fn jitter_stays_inside_the_original_eighty_to_one_twenty_percent_range() {
    let mut rng = Rng(0x1234_5678_9ABC_DEF0);
    let task = task_with(
        ScriptMode::LeftClick,
        Duration::from_millis(1000),
        100,
        true,
    );

    let mut saw_below = false;
    let mut saw_above = false;
    for _ in 0..10_000 {
        let delay = task.next_delay(&mut rng).as_millis() as u64;
        assert!((800..=1200).contains(&delay), "delay was {delay}ms");
        saw_below |= delay < 1000;
        saw_above |= delay > 1000;
    }
    assert!(saw_below && saw_above, "jitter should vary on both sides");
}

#[test]
fn jitter_off_uses_the_exact_interval() {
    let mut rng = Rng(1);
    let task = task_with(ScriptMode::LeftClick, Duration::from_millis(37), 2, false);
    for _ in 0..10 {
        assert_eq!(task.next_delay(&mut rng), Duration::from_millis(37));
    }
}

#[test]
fn scheduled_time_in_the_past_or_missing_starts_immediately() {
    let now = local_now_at(2026, 12, 24, 7, 30);
    assert_eq!(remaining_until(None, now), Duration::ZERO);
    assert_eq!(
        remaining_until(
            Some((Date::new(2026, 12, 24).unwrap(), Time::new(7, 30).unwrap())),
            now
        ),
        Duration::ZERO
    );
    assert_eq!(
        remaining_until(
            Some((Date::new(2026, 12, 24).unwrap(), Time::new(7, 29).unwrap())),
            now
        ),
        Duration::ZERO
    );
}

#[test]
fn scheduled_time_waits_for_the_remaining_minutes_and_days() {
    let now = local_now_at(2026, 12, 24, 7, 30);
    let same_day = remaining_until(
        Some((Date::new(2026, 12, 24).unwrap(), Time::new(7, 31).unwrap())),
        now,
    );
    assert_eq!(same_day, Duration::from_secs(60));

    let next_day = remaining_until(
        Some((Date::new(2026, 12, 25).unwrap(), Time::new(7, 30).unwrap())),
        now,
    );
    assert_eq!(next_day, Duration::from_secs(24 * 60 * 60));
}

#[test]
fn scheduled_wait_uses_short_slices_until_the_local_clock_reaches_the_target() {
    let (_sender, cancel) = mpsc::channel::<()>();
    let target = Some((Date::new(2026, 12, 24).unwrap(), Time::new(7, 31).unwrap()));
    let initial = local_now_at(2026, 12, 24, 7, 30);
    let now = Cell::new(LocalNow {
        second: 58,
        ..initial
    });
    let mut waits = Vec::new();

    let waited = wait_for_schedule_with(
        &cancel,
        target,
        || Some(now.get()),
        |_, duration| {
            waits.push(duration);
            let mut next = now.get();
            next.second += duration.as_secs() as u8;
            if next.second >= 60 {
                next.minute += next.second / 60;
                next.second %= 60;
            }
            now.set(next);
            true
        },
    );

    assert!(waited);
    assert_eq!(waits, vec![Duration::from_secs(1), Duration::from_secs(1)]);
}

#[test]
fn scheduled_wait_follows_the_wall_clock_after_a_manual_clock_change_or_sleep() {
    let (_sender, cancel) = mpsc::channel::<()>();
    let target = Some((Date::new(2026, 12, 24).unwrap(), Time::new(8, 0).unwrap()));
    let now = Cell::new(local_now_at(2026, 12, 24, 7, 30));
    let mut waits = Vec::new();

    let waited = wait_for_schedule_with(
        &cancel,
        target,
        || Some(now.get()),
        |_, duration| {
            waits.push(duration);
            // Simulate the clock moving past the target while the worker slept.
            now.set(local_now_at(2026, 12, 24, 8, 5));
            true
        },
    );

    assert!(waited);
    assert_eq!(waits, vec![SCHEDULE_FAR_RECHECK_INTERVAL]);
}

#[test]
fn schedule_recheck_is_coarse_only_while_the_target_is_far_away() {
    assert_eq!(
        schedule_recheck_slice(Duration::from_secs(24 * 60 * 60)),
        SCHEDULE_FAR_RECHECK_INTERVAL
    );
    assert_eq!(
        schedule_recheck_slice(Duration::from_secs(61)),
        SCHEDULE_FAR_RECHECK_INTERVAL
    );
    assert_eq!(
        schedule_recheck_slice(Duration::from_secs(60)),
        Duration::from_secs(60).min(SCHEDULE_RECHECK_INTERVAL)
    );
    assert_eq!(
        schedule_recheck_slice(Duration::from_millis(2_500)),
        SCHEDULE_RECHECK_INTERVAL
    );
    assert_eq!(
        schedule_recheck_slice(Duration::from_millis(400)),
        Duration::from_millis(400)
    );
}

#[test]
fn scheduled_wait_stops_when_cancelled() {
    let (_sender, cancel) = mpsc::channel::<()>();
    let target = Some((Date::new(2026, 12, 24).unwrap(), Time::new(8, 0).unwrap()));
    let now = local_now_at(2026, 12, 24, 7, 30);
    let mut waits = 0;

    let waited = wait_for_schedule_with(
        &cancel,
        target,
        || Some(now),
        |_, _| {
            waits += 1;
            false
        },
    );

    assert!(!waited);
    assert_eq!(waits, 1);
}

#[test]
fn normal_click_modes_need_a_positive_interval_and_count() {
    let _language = crate::test_support::english();
    let config = ClickConfig::default();
    let mut task = ClickTask::from_config(&config).unwrap();
    assert!(task.validate().is_ok());

    task.count = 0;
    assert!(task.validate().is_err());
    task.count = 1;
    task.interval = Duration::ZERO;
    assert!(task.validate().is_err());
}

#[test]
fn an_incomplete_schedule_is_rejected_instead_of_starting_immediately() {
    let _language = crate::test_support::english();
    let mut config = ClickConfig {
        trigger_date: Some(Date::new(2099, 1, 1).unwrap()),
        trigger_time: Some(Time::new(9, 30).unwrap()),
        ..ClickConfig::default()
    };
    assert!(ClickTask::from_config(&config).is_ok());

    config.trigger_time = None;
    assert_eq!(
        ClickTask::from_config(&config).unwrap_err(),
        "Choose both the trigger date and time."
    );

    config.trigger_date = None;
    config.trigger_time = Some(Time::new(9, 30).unwrap());
    assert_eq!(
        ClickTask::from_config(&config).unwrap_err(),
        "Choose both the trigger date and time."
    );
}

#[test]
fn program_launch_requires_a_path() {
    let _language = crate::test_support::english();
    let mut config = ClickConfig {
        script_mode: ScriptMode::LaunchProgram,
        ..ClickConfig::default()
    };
    assert_eq!(
        ClickTask::from_config(&config).unwrap_err(),
        "Choose a program to launch first."
    );
    config.program_path = "C:\\Windows\\notepad.exe".to_owned();
    assert!(ClickTask::from_config(&config).is_ok());
}

#[test]
fn custom_scripts_need_a_path_and_a_parsed_script() {
    let _language = crate::test_support::english();
    let mut config = ClickConfig {
        script_mode: ScriptMode::Custom,
        ..ClickConfig::default()
    };
    assert_eq!(
        ClickTask::from_config(&config).unwrap_err(),
        "Choose a script file first."
    );
    config.script_file = "a-script-that-does-not-exist.msck".to_owned();
    assert!(
        ClickTask::from_config(&config)
            .unwrap_err()
            .starts_with("Could not open script")
    );

    // A task built by hand (bypassing from_config) must still carry a parsed script.
    let mut task = task(ScriptMode::Custom);
    task.script = None;
    assert!(task.validate().is_err());
    task.script = Some(Script::parse("left_click").unwrap());
    assert!(task.validate().is_ok());

    // A script with invalid button state must fail task validation before the worker starts.
    task.script = Some(Script::parse("left_down\nleft_click").unwrap());
    assert!(task.validate().is_err());
}

#[test]
fn custom_scripts_are_snapshotted_from_the_chosen_file() {
    let dir = TempDir::new("clicker-script");
    let path = dir.join("script.msck");
    std::fs::write(&path, "delay 10\nleft_click\n").unwrap();
    let config = ClickConfig {
        script_mode: ScriptMode::Custom,
        script_file: path.to_string_lossy().into_owned(),
        // These controls do not affect a custom script; it still starts even with an
        // interval or count that would be invalid for the built-in click modes.
        interval: 0,
        click_count: 0,
        ..ClickConfig::default()
    };
    let task = ClickTask::from_config(&config).unwrap();
    assert_eq!(task.mode, ScriptMode::Custom);
    assert_eq!(
        task.script.unwrap().steps(),
        &[
            Step::Delay(Duration::from_millis(10)),
            Step::Click(MouseButton::Left)
        ]
    );
}

#[test]
fn script_loops_execute_and_count_their_nested_commands() {
    let script = Script::parse(concat!(
        "delay 0\n",
        "repeat 3\n",
        "  delay 0\n",
        "end\n",
        "repeat 2\n",
        "  repeat 2\n",
        "    delay 0\n",
        "  end\n",
        "end\n",
    ))
    .unwrap();
    let (_sender, cancel) = mpsc::channel::<()>();
    let backend = FakeBackend::default();
    let mut held = HeldButtons::new(&backend);
    let mut completed = 0;

    let result = run_steps(script.steps(), &backend, &cancel, &mut held, &mut completed);

    assert!(result.is_ok());
    assert_eq!(completed, 1 + 3 + 2 * 2);
    assert!(!held.any());
}

#[test]
fn cancelling_interrupts_a_script_delay_and_stops_further_steps() {
    let script = Script::parse("repeat 1000\n  delay 60000\n  delay 60000\nend").unwrap();
    let (sender, cancel) = mpsc::channel::<()>();
    let worker = thread::spawn(move || {
        let backend = FakeBackend::default();
        let mut held = HeldButtons::new(&backend);
        let mut completed = 0;
        let result = run_steps(script.steps(), &backend, &cancel, &mut held, &mut completed);
        (matches!(result, Err(ScriptStop::Cancelled)), completed)
    });

    // Let the worker enter the first long delay, then drop the controller's sender just
    // like Automation::stop does. `recv_timeout` must wake at once, not after 60 seconds.
    thread::sleep(Duration::from_millis(20));
    drop(sender);
    let (cancelled, completed) = worker.join().unwrap();

    assert!(cancelled);
    assert_eq!(completed, 0);
}

#[test]
fn a_disconnected_cancel_channel_is_observed_before_instant_steps() {
    let (sender, cancel) = mpsc::channel::<()>();
    assert!(!is_cancelled(&cancel));
    drop(sender);
    assert!(is_cancelled(&cancel));
    assert!(!wait_for(&cancel, Duration::ZERO));
}

#[test]
fn a_program_launch_reports_the_shell_result_when_it_finishes_first() {
    let (_cancel_sender, cancel) = mpsc::channel::<()>();
    let (result_sender, result) = mpsc::channel();
    result_sender.send(Ok(())).unwrap();
    assert_eq!(wait_for_launch(&cancel, &result), LaunchOutcome::Started);

    let (result_sender, result) = mpsc::channel();
    result_sender.send(Err("launch failed".to_owned())).unwrap();
    assert_eq!(
        wait_for_launch(&cancel, &result),
        LaunchOutcome::Failed("launch failed".to_owned())
    );
}

#[test]
fn cancelling_ends_a_program_launch_wait_while_the_shell_call_is_still_pending() {
    let (cancel_sender, cancel) = mpsc::channel::<()>();
    let (result_sender, result) = mpsc::channel::<Result<(), String>>();
    let canceller = thread::spawn(move || {
        thread::sleep(Duration::from_millis(20));
        drop(cancel_sender);
    });
    let started = Instant::now();
    let outcome = wait_for_launch(&cancel, &result);
    canceller.join().unwrap();

    assert_eq!(outcome, LaunchOutcome::Cancelled);
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "Stop must not wait for the blocking shell call"
    );
    // The simulated shell call may finish later; its late result is simply ignored.
    let _ = result_sender.send(Ok(()));
}

#[test]
fn cancelling_reports_a_lost_launch_thread_as_a_failure() {
    let (cancel_sender, cancel) = mpsc::channel::<()>();
    drop(cancel_sender);
    let (result_sender, result) = mpsc::channel::<Result<(), String>>();
    drop(result_sender);

    assert!(matches!(
        wait_for_launch(&cancel, &result),
        LaunchOutcome::Failed(_)
    ));
}

#[test]
fn cancellation_before_start_dispatches_no_action_in_any_mode() {
    for mode in [
        ScriptMode::LeftClick,
        ScriptMode::RightClick,
        ScriptMode::LeftHold,
        ScriptMode::RightHold,
        ScriptMode::ScrollUp,
        ScriptMode::ScrollDown,
        ScriptMode::LaunchProgram,
        ScriptMode::Custom,
    ] {
        let (sender, cancel) = mpsc::channel::<()>();
        drop(sender);
        let backend = FakeBackend::default();

        let report = execute_with(&backend, task(mode), &cancel);

        assert!(report.cancelled, "{mode:?}");
        assert_eq!(report.completed, 0, "{mode:?}");
        assert_eq!(backend.total_actions(), 0, "{mode:?}");
        assert!(!backend.is_stuck(), "{mode:?}");
    }
}

#[test]
fn a_failed_click_release_is_retried_and_leaves_no_button_held() {
    let _language = crate::test_support::english();
    let (sender, cancel) = mpsc::channel::<()>();
    let backend = FakeBackend {
        fail_releases_remaining: Cell::new(1),
        ..FakeBackend::default()
    };
    let mut task = task(ScriptMode::LeftClick);
    task.count = 3;

    let report = execute_with(&backend, task, &cancel);

    assert!(report.error.is_some());
    assert_eq!(report.completed, 0);
    assert_eq!(backend.press_attempts.get(), 1);
    assert_eq!(backend.release_attempts.get(), 2);
    assert!(!backend.is_stuck());
    drop(sender);
}

#[test]
fn a_script_click_with_a_failed_release_is_cleaned_up_and_reported() {
    let _language = crate::test_support::english();
    let backend = FakeBackend {
        fail_releases_remaining: Cell::new(1),
        ..FakeBackend::default()
    };
    let (_sender, cancel) = mpsc::channel::<()>();

    let report = execute_with(&backend, task(ScriptMode::Custom), &cancel);

    assert!(report.error.is_some());
    assert!(!report.cancelled);
    assert_eq!(backend.press_attempts.get(), 1);
    assert_eq!(backend.release_attempts.get(), 2);
    assert!(!backend.is_stuck());
}

#[test]
fn a_hold_stopped_before_pressing_is_distinguishable_from_a_released_hold() {
    let (cancel_sender, cancel) = mpsc::channel::<()>();
    drop(cancel_sender);
    let before = execute_with(&FakeBackend::default(), task(ScriptMode::LeftHold), &cancel);
    assert!(before.cancelled);
    assert!(!before.hold_pressed);

    let (press_sender, press_receiver) = mpsc::channel();
    let (cancel_sender, cancel_receiver) = mpsc::channel::<()>();
    let canceller = thread::spawn(move || {
        press_receiver.recv().unwrap();
        cancel_sender.send(()).unwrap();
    });
    let backend = FakeBackend {
        press_notify: Some(press_sender),
        ..FakeBackend::default()
    };
    let after = run_hold(
        &backend,
        ScriptMode::LeftHold,
        MouseButton::Left,
        &cancel_receiver,
    );
    canceller.join().unwrap();

    assert!(after.cancelled);
    assert!(after.hold_pressed);
    assert!(!backend.is_stuck());
}

#[test]
fn shutdown_cancels_a_waiting_job_and_returns_its_report() {
    let mut automation = Automation::new();
    let config = ClickConfig::default();
    let expected_mode = config.script_mode;
    automation
        .start(&config, Waker::new(|| {}), Duration::from_secs(3_600))
        .unwrap();
    assert!(automation.is_active());

    let report = automation
        .shutdown()
        .expect("shutdown should return the cancelled job's report");
    assert!(!automation.is_active());
    assert_eq!(report.mode, expected_mode);
    assert_eq!(report.completed, 0);
    assert!(report.cancelled);
    assert!(report.error.is_none());
}

#[test]
fn shutdown_keeps_a_report_sent_before_the_ui_polled() {
    let mut automation = Automation::new();
    let thread = thread::spawn(|| {});
    while !thread.is_finished() {
        thread::yield_now();
    }
    automation.job = Some(Job {
        mode: ScriptMode::LeftClick,
        cancel: None,
        thread: Some(thread),
    });
    automation
        .event_sender
        .send(JobReport::finished(ScriptMode::LeftClick, 7))
        .unwrap();

    let report = automation
        .shutdown()
        .expect("shutdown should keep the worker's report");
    assert!(!automation.is_active());
    assert_eq!(report.completed, 7);
    assert!(!report.cancelled);
    assert!(report.error.is_none());
}

#[test]
fn poll_recovers_when_a_worker_exits_without_reporting() {
    let mut automation = Automation::new();
    let thread = thread::spawn(|| {});
    automation.job = Some(Job {
        mode: ScriptMode::LeftClick,
        cancel: None,
        thread: Some(thread),
    });
    while !automation
        .job
        .as_ref()
        .unwrap()
        .thread
        .as_ref()
        .unwrap()
        .is_finished()
    {
        thread::yield_now();
    }

    let report = automation
        .poll()
        .expect("poll should report the lost worker");
    assert!(!automation.is_active());
    assert_eq!(report.completed, 0);
    assert!(report.error.is_some());
}
