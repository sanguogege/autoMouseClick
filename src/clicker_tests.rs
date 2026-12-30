use std::cell::Cell;

use super::*;
use crate::test_support::TempDir;

#[derive(Default)]
struct FakeBackend {
    press_attempts: Cell<u32>,
    release_attempts: Cell<u32>,
    wheel_attempts: Cell<u32>,
    move_attempts: Cell<u32>,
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
}

fn task_with(mode: ScriptMode, interval: Duration, count: u32, random_jitter: bool) -> ClickTask {
    ClickTask {
        mode,
        interval,
        count,
        random_jitter,
        script: Some(
            Script::parse("move 10 20\nleft_click\nscroll_up 1\nleft_down\nleft_up").unwrap(),
        ),
    }
}

fn task(mode: ScriptMode) -> ClickTask {
    task_with(mode, Duration::from_millis(500), 5, false)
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
    let script = task.script.unwrap();
    let steps: Vec<&Step> = script.steps().iter().map(|node| &node.step).collect();
    assert_eq!(
        steps,
        vec![
            &Step::Delay(Duration::from_millis(10)),
            &Step::Click(MouseButton::Left)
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
    let mut held = HeldInput::new(&backend);
    let mut completed = 0;

    let result = run_steps(script.steps(), &backend, &cancel, &mut held, &mut completed);

    assert!(result.is_ok());
    assert_eq!(completed, 1 + 3 + 2 * 2);
    assert!(!held.any_button());
}

#[test]
fn cancelling_interrupts_a_script_delay_and_stops_further_steps() {
    let script = Script::parse("repeat 1000\n  delay 60000\n  delay 60000\nend").unwrap();
    let (sender, cancel) = mpsc::channel::<()>();
    let worker = thread::spawn(move || {
        let backend = FakeBackend::default();
        let mut held = HeldInput::new(&backend);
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
fn cancellation_before_start_dispatches_no_action_in_any_mode() {
    for mode in [
        ScriptMode::LeftClick,
        ScriptMode::RightClick,
        ScriptMode::LeftHold,
        ScriptMode::RightHold,
        ScriptMode::ScrollUp,
        ScriptMode::ScrollDown,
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
fn release_errors_are_reported_with_mode_appropriate_wording() {
    let _language = crate::test_support::english();
    let button_only = combine_errors(FailureKind::Finished, Some("button detail".to_owned()));
    assert_eq!(
        button_only.as_deref(),
        Some("Could not release a held mouse button: button detail")
    );

    let stopped = combine_errors(FailureKind::Stopped, Some("button detail".to_owned()));
    assert_eq!(
        stopped.as_deref(),
        Some("Could not release a held mouse button after Stop: button detail")
    );

    let failed = combine_errors(
        FailureKind::Failed("primary error"),
        Some("button detail".to_owned()),
    );
    assert_eq!(
        failed.as_deref(),
        Some("primary error Also, a held mouse button could not be released: button detail")
    );

    assert_eq!(combine_errors(FailureKind::Finished, None), None);
}

#[test]
fn shutdown_cancels_a_waiting_job_and_returns_its_report() {
    let dir = TempDir::new("clicker-shutdown");
    let path = dir.join("wait.msck");
    std::fs::write(&path, "delay 3600000\n").unwrap();
    let mut automation = Automation::new();
    let config = ClickConfig {
        script_mode: ScriptMode::Custom,
        script_file: path.to_string_lossy().into_owned(),
        ..ClickConfig::default()
    };
    let expected_mode = config.script_mode;
    automation.start(&config, Waker::new(|| {})).unwrap();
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
