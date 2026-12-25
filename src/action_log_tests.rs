use super::*;
use crate::test_support::{TempDir, wait_for_log_results};

fn append_line(path: &Path, message: &str) -> io::Result<()> {
    append_line_with_limit(path, message, MAX_LOG_BYTES)
}

fn append_line_with_limit(path: &Path, message: &str, limit: u64) -> io::Result<()> {
    let line = format!("{} {message}\n", timestamp());
    append_preformatted_with_limit(path, &line, limit)
}

#[test]
fn timestamps_include_date_time_and_milliseconds() {
    let now = LocalNow {
        year: 2026,
        month: 12,
        day: 24,
        hour: 9,
        minute: 5,
        second: 7,
        millis: 42,
    };
    assert_eq!(format_timestamp(now), "2026-12-24 09:05:07.042");
}

#[test]
fn quoting_keeps_a_value_on_one_line() {
    assert_eq!(
        quote("C:\\Program Files\\app.exe"),
        r#""C:\\Program Files\\app.exe""#
    );
    assert_eq!(
        quote("line one\nline \"two\""),
        r#""line one\nline \"two\"""#
    );
}

#[test]
fn lines_are_appended_to_a_created_directory() {
    let dir = TempDir::new("action-log");
    let path = dir.join("nested/actions.log");
    append_line(&path, "job started mode=left-click").unwrap();
    append_line(&path, "job finished completed=3").unwrap();

    let text = fs::read_to_string(&path).unwrap();
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines.len(), 2);
    assert!(lines[0].ends_with(" job started mode=left-click"));
    assert!(lines[1].ends_with(" job finished completed=3"));
    assert!(lines.iter().all(|line| line.len() > 24));
}

#[test]
fn the_log_rotates_to_one_backup_before_exceeding_the_limit() {
    let dir = TempDir::new("action-log-rotate");
    let path = dir.join("nested/actions.log");
    let message = "job finished completed=1234567890";
    // One timestamped line is 58 bytes, so the first line fits and the second rotates.
    let limit = 70;
    append_line_with_limit(&path, message, limit).unwrap();
    append_line_with_limit(&path, message, limit).unwrap();

    let backup = backup_path(&path);
    let current = fs::read_to_string(&path).unwrap();
    let previous = fs::read_to_string(&backup).unwrap();
    assert_eq!(current.lines().count(), 1);
    assert_eq!(previous.lines().count(), 1);
    assert!(current.trim_end().ends_with(message));
    assert!(previous.trim_end().ends_with(message));
}

#[test]
fn queued_lines_are_written_in_order_by_the_background_writer() {
    let dir = TempDir::new("action-log-async");
    let path = dir.join("actions.log");
    let log = ActionLog::new(path.clone());
    log.append("job started mode=left-click").unwrap();
    log.append("job finished completed=3").unwrap();

    let results = wait_for_log_results(&log, 2);
    assert_eq!(results.len(), 2);
    assert!(results.iter().all(Result::is_ok));

    let text = fs::read_to_string(&path).unwrap();
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines.len(), 2);
    assert!(lines[0].ends_with(" job started mode=left-click"));
    assert!(lines[1].ends_with(" job finished completed=3"));
}

#[test]
fn dropping_the_writer_drains_queued_lines_before_returning() {
    let dir = TempDir::new("action-log-drop");
    let path = dir.join("actions.log");
    {
        let log = ActionLog::new(path.clone());
        log.append("job started mode=left-click").unwrap();
        log.append("job stopped completed=1").unwrap();
    }

    let text = fs::read_to_string(&path).unwrap();
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines.len(), 2);
    assert!(lines[0].ends_with(" job started mode=left-click"));
    assert!(lines[1].ends_with(" job stopped completed=1"));
}

#[test]
fn a_full_queue_is_rejected_without_blocking_the_caller() {
    let _language = crate::test_support::english();
    let path = PathBuf::from("unused/actions.log");
    let (command_sender, _commands) = mpsc::sync_channel::<Command>(QUEUE_CAPACITY);
    let (_result_sender, results) = mpsc::channel();
    let log = ActionLog {
        path,
        writer: Writer::Running(command_sender),
        results,
        waker: Arc::new(Mutex::new(None)),
        worker: None,
    };
    for index in 0..QUEUE_CAPACITY {
        log.append(format!("line {index}")).unwrap();
    }

    assert_eq!(
        log.append("overflow").unwrap_err(),
        "The action log queue is full."
    );
}

#[cfg(windows)]
#[test]
fn a_queued_line_keeps_the_timestamp_from_when_it_was_queued() {
    let dir = TempDir::new("action-log-queued-time");
    let path = dir.join("actions.log");
    let log = ActionLog::new(path.clone());
    let before = timestamp();
    log.append("job started mode=left-click").unwrap();
    // Give a writer that stamps lines late plenty of time to fall behind the event.
    std::thread::sleep(Duration::from_millis(80));
    let results = wait_for_log_results(&log, 1);
    assert!(results.iter().all(Result::is_ok));
    let after = timestamp();

    let text = fs::read_to_string(&path).unwrap();
    let line = text.lines().next().unwrap();
    let stamped = &line[..23];
    assert!(
        stamped >= before.as_str() && stamped < after.as_str(),
        "the line should carry the enqueue time ({before}..{after}), got {stamped}"
    );
}

#[cfg(windows)]
#[test]
fn appending_waits_for_the_shared_action_log_lock() {
    let dir = TempDir::new("action-log-lock");
    let path = dir.join("actions.log");
    let lock = lock_log().unwrap();
    let (done_sender, done) = mpsc::channel();
    let worker_path = path.clone();
    let worker = thread::spawn(move || {
        append_line(&worker_path, "job started mode=left-click").unwrap();
        let _ = done_sender.send(());
    });

    assert!(
        done.recv_timeout(Duration::from_millis(80)).is_err(),
        "an append from another thread must wait while the log lock is held"
    );
    drop(lock);
    done.recv_timeout(Duration::from_secs(2))
        .expect("the append should proceed once the lock is released");
    worker.join().unwrap();
}
