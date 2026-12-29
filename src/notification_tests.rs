use super::*;

#[test]
fn a_notification_expires_six_seconds_after_it_was_shown() {
    let notification = Notification::new(
        "Something failed".to_owned(),
        NotificationKind::Error,
        Duration::from_secs(2),
    );
    assert_eq!(notification.deadline(), Duration::from_secs(8));
    assert!(!notification.expired(Duration::from_millis(7_999)));
    assert!(notification.expired(Duration::from_secs(8)));
    assert!(notification.expired(Duration::from_secs(9)));
}
