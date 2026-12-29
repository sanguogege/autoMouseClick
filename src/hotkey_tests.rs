use std::thread::JoinHandle;

use super::*;
use crate::test_support::combo;

fn active(
    combo: KeyCombo,
    thread: std::thread::JoinHandle<()>,
    running: Arc<AtomicBool>,
    presses: std::sync::mpsc::Receiver<()>,
) -> Active {
    Active {
        combo,
        worker: WorkerThread {
            thread_id: 0,
            running,
            thread: Some(thread),
        },
        presses,
    }
}

#[cfg(windows)]
#[test]
fn a_finished_listener_is_not_mistaken_for_an_active_hotkey() {
    let mut service = HotkeyService::new(Waker::new(|| {}));
    let key = combo(true, false, false, 0x4B);
    let thread = std::thread::spawn(|| {});
    while !thread.is_finished() {
        std::thread::yield_now();
    }
    let (_press_sender, presses) = mpsc::channel();
    service.requested = Some(key);
    service.active = Some(active(
        key,
        thread,
        Arc::new(AtomicBool::new(true)),
        presses,
    ));

    assert!(!service.has_active());
    service.forget_finished_listener();
    assert!(service.active.is_none());
    assert!(service.requested.is_none());
}

#[cfg(windows)]
#[test]
fn a_listener_that_cleared_its_flag_is_not_active_before_its_thread_finishes() {
    let mut service = HotkeyService::new(Waker::new(|| {}));
    let (done_sender, done_receiver) = mpsc::channel();
    let thread = std::thread::spawn(move || {
        let _ = done_receiver.recv();
    });
    let key = combo(true, false, false, 0x4B);
    let (_press_sender, presses) = mpsc::channel();
    service.requested = Some(key);
    service.active = Some(active(
        key,
        thread,
        Arc::new(AtomicBool::new(false)),
        presses,
    ));

    assert!(!service.has_active());
    done_sender.send(()).unwrap();
}

#[cfg(windows)]
#[test]
fn stopping_an_active_listener_discards_queued_presses() {
    let mut service = HotkeyService::new(Waker::new(|| {}));
    let thread = std::thread::spawn(|| {});
    let key = combo(true, false, false, 0x4B);
    let (press_sender, presses) = mpsc::channel();
    service.active = Some(active(
        key,
        thread,
        Arc::new(AtomicBool::new(false)),
        presses,
    ));
    press_sender.send(()).unwrap();

    service.stop_active();

    assert_eq!(service.take_press_count(), 0);
}

#[cfg(windows)]
#[test]
fn a_stalled_listener_blocks_rebinding_its_combination_until_it_exits() {
    let _language = crate::test_support::english();
    let stalled = combo(true, true, true, 0x86); // F23
    let mut service = HotkeyService::new(Waker::new(|| {}));
    let running = Arc::new(AtomicBool::new(true));
    service.stalled.push(StalledListener {
        combo: stalled,
        running: Arc::clone(&running),
    });

    assert!(service.rebind(Some(stalled)).is_err());
    assert!(!service.has_active());

    running.store(false, Ordering::Release);
    service.prune_stalled();
    assert!(service.stalled.is_empty());
}

#[cfg(windows)]
#[test]
fn a_stalled_combination_does_not_tear_down_the_working_hotkey() {
    let _language = crate::test_support::english();
    let working = combo(true, false, false, 0x4B);
    let stalled = combo(true, true, true, 0x86); // F23
    let (release_sender, release_receiver) = mpsc::channel::<()>();
    let thread = std::thread::spawn(move || {
        let _ = release_receiver.recv();
    });
    let running = Arc::new(AtomicBool::new(true));
    let (_press_sender, presses) = mpsc::channel();
    let mut service = HotkeyService::new(Waker::new(|| {}));
    service.requested = Some(working);
    service.active = Some(active(working, thread, Arc::clone(&running), presses));
    service.stalled.push(StalledListener {
        combo: stalled,
        running: Arc::new(AtomicBool::new(true)),
    });

    assert!(service.rebind(Some(stalled)).is_err());
    assert_eq!(service.requested, Some(working));
    assert!(service.has_active());
    assert_eq!(service.active_combo(), Some(working));

    // Let the stand-in listener finish so dropping the service joins it immediately.
    let _ = release_sender.send(());
    while !service.active.as_ref().is_some_and(|active| {
        active
            .worker
            .thread
            .as_ref()
            .is_some_and(JoinHandle::is_finished)
    }) {
        std::thread::yield_now();
    }
}

#[cfg(windows)]
#[test]
fn a_listener_guard_clears_state_and_wakes_when_the_thread_unwinds() {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    let running = Arc::new(AtomicBool::new(true));
    let woke = Arc::new(AtomicBool::new(false));
    let woke_flag = Arc::clone(&woke);
    let result = catch_unwind(AssertUnwindSafe(|| {
        let _guard = ListenerGuard {
            running: Arc::clone(&running),
            waker: Waker::new(move || woke_flag.store(true, Ordering::Release)),
            notify: true,
            registered: false,
        };
        panic!("simulated listener panic");
    }));

    assert!(result.is_err());
    assert!(!running.load(Ordering::Acquire));
    assert!(woke.load(Ordering::Acquire));
}

#[cfg(windows)]
#[test]
fn a_listener_guard_unregisters_a_real_hotkey_when_dropped() {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey, UnregisterHotKey,
    };

    let modifiers = MOD_NOREPEAT | MOD_CONTROL | MOD_ALT | MOD_SHIFT;
    // F19 is unlikely to be taken by another application. If it is, there is nothing this
    // test can prove about unregistering it, so skip rather than fail unrelated runs.
    let Ok(()) = (unsafe { RegisterHotKey(None, HOTKEY_ID, modifiers, 0x82) }) else {
        return;
    };
    {
        let _guard = ListenerGuard {
            running: Arc::new(AtomicBool::new(true)),
            waker: Waker::new(|| {}),
            notify: false,
            registered: true,
        };
    }
    // Registering the same combination again only succeeds if the guard released it.
    let reused = unsafe { RegisterHotKey(None, HOTKEY_ID, modifiers, 0x82) };
    assert!(
        reused.is_ok(),
        "the listener guard should have unregistered its key"
    );
    if reused.is_ok() {
        // SAFETY: this thread registered the hotkey above.
        unsafe {
            let _ = UnregisterHotKey(None, HOTKEY_ID);
        }
    }
}

#[cfg(windows)]
#[test]
fn a_stalled_recording_combination_restores_the_suspended_key() {
    let _language = crate::test_support::english();
    let previous = combo(true, true, true, 0x84); // F21
    let stalled = combo(true, true, true, 0x85); // F22
    let mut service = HotkeyService::new(Waker::new(|| {}));
    assert!(service.rebind(Some(previous)).is_ok());
    assert!(service.rebind(None).is_ok());
    assert_eq!(service.suspended, Some(previous));
    service.stalled.push(StalledListener {
        combo: stalled,
        running: Arc::new(AtomicBool::new(true)),
    });

    assert!(service.rebind(Some(stalled)).is_err());
    assert_eq!(service.active_combo(), Some(previous));
    assert!(service.suspended.is_none());
    assert!(service.is_stalled(stalled));
}

#[cfg(windows)]
#[test]
fn a_failed_registration_after_suspension_restores_the_previous_key() {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey, UnregisterHotKey,
    };

    // Obscure function-key combinations keep the test away from keys another application
    // might register.
    let occupied = combo(true, true, true, 0x86); // F23
    let previous = combo(true, true, true, 0x87); // F24

    let (ready_sender, ready) = mpsc::channel();
    let (release_sender, release) = mpsc::channel::<()>();
    let blocker = std::thread::spawn(move || {
        let modifiers = MOD_NOREPEAT | MOD_CONTROL | MOD_ALT | MOD_SHIFT;
        // SAFETY: registering a hotkey on this thread's queue has no pointer preconditions.
        let registered =
            unsafe { RegisterHotKey(None, HOTKEY_ID, modifiers, u32::from(occupied.virtual_key)) };
        let _ = ready_sender.send(registered.is_ok());
        if registered.is_ok() {
            let _ = release.recv();
            // SAFETY: unregistering the key from the thread that registered it.
            unsafe {
                let _ = UnregisterHotKey(None, HOTKEY_ID);
            }
        }
    });
    // Another program may already own one of these test combinations; the test proves nothing
    // in that environment, so skip it rather than fail an unrelated run.
    if !ready.recv().unwrap_or(false) {
        return;
    }

    let mut service = HotkeyService::new(Waker::new(|| {}));
    if service.rebind(Some(previous)).is_err() {
        let _ = release_sender.send(());
        let _ = blocker.join();
        return;
    }
    assert_eq!(service.active_combo(), Some(previous));

    // Recording suspends global hotkeys, then the recorded combination turns out to be
    // taken. The key that worked before recording must come back.
    assert!(service.rebind(None).is_ok());
    assert!(!service.has_active());
    assert!(service.rebind(Some(occupied)).is_err());
    assert_eq!(service.active_combo(), Some(previous));

    drop(service);
    let _ = release_sender.send(());
    let _ = blocker.join();
}
