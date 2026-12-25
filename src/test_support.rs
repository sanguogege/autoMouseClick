//! Shared helpers for tests that need isolated temporary files or common fixtures.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::action_log::ActionLog;
use crate::config::KeyCombo;
use crate::i18n::{EN_US, translations};

static NEXT_TEMP_DIR: AtomicU64 = AtomicU64::new(0);
static LANGUAGE_LOCK: Mutex<()> = Mutex::new(());

/// An isolated temporary directory that is removed when the guard is dropped.
pub(crate) struct TempDir {
    path: PathBuf,
}

impl TempDir {
    pub(crate) fn new(label: &str) -> Self {
        let sequence = NEXT_TEMP_DIR.fetch_add(1, Ordering::Relaxed);
        let elapsed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_nanos());
        let path = std::env::temp_dir().join(format!(
            "autoMouseClick-{label}-{}-{elapsed}-{sequence}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create test temporary directory");
        Self { path }
    }

    pub(crate) fn join(&self, child: impl AsRef<Path>) -> PathBuf {
        self.path.join(child)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Builds a custom hotkey combination for tests.
pub(crate) fn combo(ctrl: bool, alt: bool, shift: bool, virtual_key: u16) -> KeyCombo {
    KeyCombo {
        ctrl,
        alt,
        shift,
        virtual_key,
    }
}

/// Serializes tests that format localized text and pins the active language for their
/// whole run, restoring a fresh catalog each time.
pub(crate) struct LanguageGuard {
    _guard: MutexGuard<'static, ()>,
}

pub(crate) fn set(tag: &str) -> LanguageGuard {
    let guard = LANGUAGE_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    translations().install();
    cpui::i18n::set_language(tag);
    LanguageGuard { _guard: guard }
}

pub(crate) fn english() -> LanguageGuard {
    set(EN_US)
}

/// Waits for `expected` background action log writes and returns their results.
pub(crate) fn wait_for_log_results(log: &ActionLog, expected: usize) -> Vec<Result<(), String>> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut results = Vec::new();
    while results.len() < expected {
        results.extend(log.take_results());
        if results.len() < expected {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for action log writes"
            );
            thread::sleep(Duration::from_millis(1));
        }
    }
    results
}
