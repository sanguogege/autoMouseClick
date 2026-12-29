#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod action_log;
mod calendar_popup;
mod clicker;
mod clock;
mod config;
mod config_panel;
mod hotkey;
mod hotkey_record;
mod i18n;
mod mouse_input;
mod notification;
mod script;
#[cfg(test)]
mod test_support;
mod theme;
mod threading;
mod title_bar;

use std::collections::VecDeque;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use cpui::{App, AppControl, Options, Style, TextScale, Ui, Waker, t};

use crate::clicker::{Automation, JobReport};
use crate::config::{ClickConfig, Hotkey, ScriptMode, Settings};
use crate::config_panel::ConfigPanel;
use crate::hotkey::HotkeyService;
use crate::hotkey_record::HotkeyRecorder;

/// The content area: the smallest size that fits the shared control grid and the widest label
/// in either language. It stays fixed when the interface language changes.
const CONTENT_WIDTH: f32 = 388.0;
const CONTENT_HEIGHT: f32 = 238.0;

/// A subtly rounded, coloured frame around the content. Its top edge is thicker and uses the
/// brighter accent, while the sides and bottom use the deeper frame colour.
const WINDOW_RADIUS: f32 = 2.0;
const WINDOW_SIDE_BORDER: f32 = 1.0;
const WINDOW_TOP_BORDER: f32 = 3.0;
/// Transparent room around the card for its drop shadow, inside the window bounds.
const SHADOW_PADDING: f32 = 20.0;
const SHADOW_BLUR: f32 = 18.0;
const SHADOW_OFFSET_Y: f32 = 3.0;

const CARD_WIDTH: f32 = CONTENT_WIDTH + 2.0 * WINDOW_SIDE_BORDER;
const CARD_HEIGHT: f32 = CONTENT_HEIGHT + WINDOW_TOP_BORDER + WINDOW_SIDE_BORDER;
const WINDOW_WIDTH: f32 = CARD_WIDTH + 2.0 * SHADOW_PADDING;
const WINDOW_HEIGHT: f32 = CARD_HEIGHT + 2.0 * SHADOW_PADDING;

/// Delay before retrying a failed settings save without waiting for another edit.
const SAVE_RETRY_DELAY: Duration = Duration::from_secs(5);

/// Persistence bookkeeping for the current settings: the last successful baseline, the most
/// recent attempt, and the backoff state for a failed save.
struct SaveState {
    last_saved: Settings,
    /// The last settings whose save was attempted. While an attempt is waiting for its retry
    /// deadline this prevents retrying every frame; changing a setting allows an immediate try.
    last_save_attempt: Option<Settings>,
    /// The latest save failure. The title bar keeps a warning icon while this is set, until a
    /// save succeeds or the user returns to the already-persisted settings.
    save_error: Option<String>,
    save_retry_at: Option<Instant>,
    /// Whether one background timer is already waiting to wake us for the next save retry.
    /// There is at most one such thread, even when several edits fail before it fires.
    save_retry_pending: Arc<AtomicBool>,
    /// Set when a retry timer thread could not be created for the current deadline. It keeps the
    /// UI from attempting to spawn a broken timer on every frame; a new save attempt clears it.
    save_retry_timer_failed: bool,
}

impl SaveState {
    fn new(settings: Settings) -> Self {
        Self {
            last_saved: settings,
            last_save_attempt: None,
            save_error: None,
            save_retry_at: None,
            save_retry_pending: Arc::new(AtomicBool::new(false)),
            save_retry_timer_failed: false,
        }
    }

    fn clear_failure(&mut self) {
        self.last_save_attempt = None;
        self.save_error = None;
        self.save_retry_at = None;
        self.save_retry_timer_failed = false;
    }
}

struct AutoMouseClick {
    config: ClickConfig,
    /// The active interface language, kept in sync with the title-bar switch so persistence
    /// checks do not have to allocate the tag every frame.
    language: Option<String>,
    calendar_armed: bool,
    automation: Automation,
    hotkeys: Option<HotkeyService>,
    hotkey_requested: Option<Hotkey>,
    /// The last hotkey Windows actually registered. A failed change rolls back to this so the
    /// Start/Stop key keeps working.
    hotkey_working: Option<Hotkey>,
    hotkey_recorder: HotkeyRecorder,
    /// Whether the selected hotkey is currently not registered. The form shows this persistently
    /// instead of continuing to advertise the key on the Start/Stop button.
    hotkey_unavailable: bool,
    /// Whether the active job should append its finish/stop/failure line to the action log.
    /// Captured when the job starts so toggling the checkbox mid-job cannot split one job's log.
    job_logging: bool,
    action_log: action_log::ActionLog,
    /// The latest action log write failure, used to avoid repeating the same notice.
    log_error: Option<String>,
    notices: VecDeque<notification::Notice>,
    save: SaveState,
    /// The notification currently sliding in, staying or fading out at the card's bottom edge.
    active_notification: Option<notification::Notification>,
}

impl AutoMouseClick {
    fn new(settings: Settings) -> Self {
        let settings = settings.with_active_language();
        Self {
            config: settings.config.clone(),
            language: settings.language.clone(),
            calendar_armed: false,
            automation: Automation::new(),
            hotkeys: None,
            hotkey_requested: None,
            hotkey_working: None,
            hotkey_recorder: HotkeyRecorder::default(),
            hotkey_unavailable: false,
            job_logging: false,
            action_log: action_log::ActionLog::new(action_log::file_path()),
            log_error: None,
            notices: VecDeque::new(),
            save: SaveState::new(settings),
            active_notification: None,
        }
    }

    fn notify(&mut self, message: impl Into<String>) {
        self.notify_kind(notification::NotificationKind::Error, message);
    }

    fn notify_kind(&mut self, kind: notification::NotificationKind, message: impl Into<String>) {
        let notice = notification::Notice::new(message, kind);
        // Retrying a failing action can produce the same error again while it is already on
        // screen or queued; keep one copy so repeated clicks cannot build a long backlog.
        // Successful/neutral task results are never deduplicated: two identical results in a
        // row are two separate events the user should see.
        if kind == notification::NotificationKind::Error {
            let already_showing = self
                .active_notification
                .as_ref()
                .is_some_and(|active| active.kind == kind && active.message == notice.message);
            let already_queued = self
                .notices
                .iter()
                .any(|queued| queued.kind == kind && queued.message == notice.message);
            if already_showing || already_queued {
                return;
            }
        }
        self.notices.push_back(notice);
    }

    /// The button and the hotkey are the same switch: an idle app starts a job and an active
    /// app asks the worker to stop. Clicking the button waits three seconds; the hotkey does not.
    fn toggle(&mut self, waker: Waker, delay: Duration) {
        // Whether this click starts or stops the job, it also gives a hotkey that failed to
        // register earlier another chance. If it is already registered this is a no-op in
        // `sync_hotkey`.
        self.hotkey_requested = None;

        if self.automation.is_active() {
            self.automation.stop();
            waker.wake();
            return;
        }

        match self.automation.start(&self.config, waker.clone(), delay) {
            Ok(()) => {
                self.job_logging = self.config.log;
                if self.job_logging {
                    let line = job_start_log_line(&self.config);
                    self.log_line(&line);
                }
            }
            Err(error) => {
                self.job_logging = false;
                if self.config.log {
                    let line = format!("job rejected error={}", action_log::quote(&error));
                    self.log_line(&line);
                }
                self.notify(error);
                waker.wake();
            }
        }
    }

    /// Queues one line for the background action log writer.
    fn log_line(&mut self, message: &str) {
        if let Err(detail) = self.action_log.append(message.to_owned()) {
            self.report_log_error(detail);
        }
    }

    /// Applies completed background log writes. Success clears the persistent error state; a
    /// failure is reported through the notice queue without repeating the same error.
    fn drain_log_results(&mut self) {
        for result in self.action_log.take_results() {
            match result {
                Ok(()) => self.log_error = None,
                Err(detail) => self.report_log_error(detail),
            }
        }
    }

    fn report_log_error(&mut self, detail: String) {
        let path = self.action_log.path().display().to_string();
        let message = t!("error-log-actions", path = path, detail = detail).to_string();
        let is_new_error = self.log_error.as_deref() != Some(message.as_str());
        self.log_error = Some(message.clone());
        if is_new_error {
            eprintln!("{message}");
            self.notify(message);
        }
    }

    /// Handles the worker's final report: writes the result to the action log when the job
    /// started with logging enabled and shows a notice for completion, cancellation or failure.
    fn handle_report(&mut self, report: JobReport) {
        let logging = self.job_logging;
        self.job_logging = false;
        let log_line = logging.then(|| match (&report.error, report.cancelled) {
            (Some(error), _) => {
                let outcome = if report.cancelled {
                    "stopped"
                } else {
                    "failed"
                };
                format!(
                    "job {outcome} completed={} error={}",
                    report.completed,
                    action_log::quote(error)
                )
            }
            (None, true) if report.launch_pending => {
                format!(
                    "job stopped completed={} launch_pending=true",
                    report.completed
                )
            }
            (None, true) => format!("job stopped completed={}", report.completed),
            (None, false) => format!("job finished completed={}", report.completed),
        });
        if let Some(line) = log_line {
            self.log_line(&line);
        }
        if let Some(error) = report.error {
            self.notify(error);
        } else if report.cancelled {
            self.notify_kind(
                notification::NotificationKind::Info,
                stopped_notice(&report),
            );
        } else {
            self.notify_kind(
                notification::NotificationKind::Success,
                finished_notice(report.mode, report.completed),
            );
        }
    }

    /// Cancels and joins a still-running worker during shutdown, recording its final result.
    fn finish_active_job(&mut self) {
        if let Some(report) = self.automation.shutdown() {
            self.handle_report(report);
        }
    }

    /// Keeps the global listener on the hotkey currently selected in the form.
    fn sync_hotkey(&mut self, waker: Waker) {
        let desired = self.config.hotkey;
        if self.hotkey_requested == Some(desired) {
            // A recorded custom entry is the placeholder for "no global hotkey while
            // recording", and `hotkey_unavailable` means the last registration attempt failed
            // and is deliberately not retried every frame. Otherwise the listener thread is
            // expected to be alive; if it ended on its own, fall through and register again.
            let satisfied = desired == Hotkey::RecordCustom
                || self.hotkey_unavailable
                || self.hotkeys.as_ref().is_some_and(HotkeyService::has_active);
            if satisfied {
                return;
            }
        }

        let service = self
            .hotkeys
            .get_or_insert_with(|| HotkeyService::new(waker.clone()));
        // RecordCustom resolves to None, which suspends global hotkeys until a combination has
        // been captured or Escape restores the previous choice.
        match service.rebind(desired.key_combo()) {
            Ok(()) => {
                let recovered = self.hotkey_unavailable;
                self.hotkey_unavailable = false;
                self.hotkey_requested = Some(desired);
                if desired != Hotkey::RecordCustom {
                    self.hotkey_working = Some(desired);
                }
                if recovered {
                    waker.wake();
                }
            }
            Err(error) => {
                // The service may have restored the previously registered key, including the
                // key that was suspended while recording the failed combination. Ask the
                // service what is really registered instead of assuming the fallback worked.
                let restored = service.active_combo().map(Hotkey::from_combo);
                self.hotkey_unavailable = restored.is_none();
                eprintln!("{error}");
                if let Some(restored) = restored {
                    // Show the restored key again so the selection and the Start/Stop label
                    // match the listener that is actually running.
                    self.hotkey_working = Some(restored);
                    self.config.hotkey = restored;
                    self.hotkey_requested = Some(restored);
                    self.notify(error);
                } else {
                    // Nothing is registered now. Keep the key the next Start/Stop click will
                    // retry visible; when a previous selection exists, roll the form back to it
                    // so the notice names the same key the button retries.
                    if let Some(previous) = self.hotkey_working
                        && previous != desired
                    {
                        self.config.hotkey = previous;
                    }
                    // Mark this selection as tried so the next frame does not immediately
                    // retry and report a second error. Clicking Start or Stop, or changing the
                    // hotkey, clears/updates this and retries.
                    self.hotkey_requested = Some(self.config.hotkey);
                    // The old fallback is no longer a working key, so a later failed selection
                    // must not try to roll back to it.
                    self.hotkey_working = None;
                    let action = if self.automation.is_active() {
                        t!("stop-without-hotkey")
                    } else {
                        t!("start-without-hotkey")
                    }
                    .to_string();
                    self.notify(
                        t!(
                            "hotkey-unavailable",
                            hotkey = self.config.hotkey.display_label(),
                            action = action
                        )
                        .to_string(),
                    );
                }
                waker.wake();
            }
        }
    }

    /// Saves changed settings. While recording a hotkey, the form temporarily holds
    /// `RecordCustom`; persistence is paused so exiting then cannot replace the confirmed key
    /// with the placeholder.
    fn persist_to(&mut self, path: &Path) -> Option<Result<(), String>> {
        if self.hotkey_recorder.is_recording() || self.config.hotkey == Hotkey::RecordCustom {
            return None;
        }
        let language = self.language.as_deref();
        if self
            .save
            .last_saved
            .matches_persisted(&self.config, language)
        {
            // Returning to the saved settings clears any failed attempt, so changing back to the
            // same unsaved value later is allowed to try again.
            self.save.clear_failure();
            return None;
        }
        if self
            .save
            .last_save_attempt
            .as_ref()
            .is_some_and(|attempt| attempt.matches_persisted(&self.config, language))
            && self
                .save
                .save_retry_at
                .is_none_or(|retry_at| Instant::now() < retry_at)
        {
            return None;
        }
        let settings = Settings {
            config: self.config.clone(),
            language: self.language.clone(),
        };
        self.save.last_save_attempt = Some(settings.clone());
        self.save.save_retry_at = None;
        self.save.save_retry_timer_failed = false;
        match settings.save_to(path) {
            Ok(()) => {
                self.save.last_saved = settings;
                self.save.last_save_attempt = None;
                self.save.save_error = None;
                self.save.save_retry_timer_failed = false;
                Some(Ok(()))
            }
            Err(error) => {
                let message = t!("error-save-settings", detail = error.to_string()).to_string();
                let is_new_error = self.save.save_error.as_deref() != Some(message.as_str());
                self.save.save_error = Some(message.clone());
                self.save.save_retry_at = Some(Instant::now() + SAVE_RETRY_DELAY);
                if is_new_error {
                    eprintln!("{message}");
                    self.notify(message.clone());
                }
                Some(Err(message))
            }
        }
    }

    /// Saves changed settings. A failed attempt is retried after a delay even when the user makes
    /// no further edits. Only the first occurrence of a save error becomes a toast; the title bar
    /// keeps a persistent warning until the settings are safely on disk or reverted.
    fn persist(&mut self, waker: &Waker) {
        let had_error = self.save.save_error.is_some();
        let path = Settings::file_path();
        match self.persist_to(&path) {
            Some(Err(_)) => {
                // Redraw the persistent warning; the retry itself is driven by the timer below.
                waker.wake();
            }
            _ if had_error && self.save.save_error.is_none() => waker.wake(),
            _ => {}
        }
        self.ensure_save_retry(waker);
    }

    /// Arms at most one background timer for the current retry deadline. If an edit while a save
    /// is still failing pushes the deadline later, the timer already waiting is reused: when it
    /// wakes, `persist` sees that the new deadline has not arrived and arms another one for the
    /// remaining time. Recording pauses persistence and therefore arms no timer.
    fn ensure_save_retry(&mut self, waker: &Waker) {
        let Some(retry_at) = self.save.save_retry_at else {
            return;
        };
        if self.save.save_error.is_none()
            || self.hotkey_recorder.is_recording()
            || self.config.hotkey == Hotkey::RecordCustom
            || self.save.save_retry_timer_failed
        {
            return;
        }
        if self.save.save_retry_pending.swap(true, Ordering::AcqRel) {
            return;
        }
        let delay = retry_at.saturating_duration_since(Instant::now());
        let waker = waker.clone();
        let pending = Arc::clone(&self.save.save_retry_pending);
        let spawned = std::thread::Builder::new()
            .name("auto-mouse-save-retry".to_owned())
            .spawn(move || {
                std::thread::sleep(delay);
                pending.store(false, Ordering::Release);
                waker.wake();
            });
        if let Err(error) = spawned {
            self.save.save_retry_pending.store(false, Ordering::Release);
            self.save.save_retry_timer_failed = true;
            eprintln!("Could not schedule a settings retry: {error}");
        }
    }
}

impl App for AutoMouseClick {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        if ui.window() == calendar_popup::window() {
            // Close on blur, but only after the popup has actually received focus once.
            if !ui.window_focused() && self.calendar_armed {
                ui.close_window();
                return;
            }
            if ui.window_focused() {
                self.calendar_armed = true;
            }
            calendar_popup::show(ui, &mut self.config.trigger_date);
            return;
        }

        if !ui.is_window_open(calendar_popup::window()) {
            self.calendar_armed = false;
        }

        let theme = theme::app_theme();
        let mut start_clicked = false;
        let mut panel_notice = None;

        // The window itself is transparent. The card is smaller than this root so its shadow
        // has room to spread outside the card without being clipped.
        ui.container(
            Style::column()
                .w_fill()
                .h_fill()
                .items_center()
                .justify_center(),
        )
        .children(|ui| {
            // Shadow on the outer box; the rounded frame lives on the clipped inner box so the
            // shadow can still spread outside the card.
            ui.container(
                Style::column()
                    .w(CARD_WIDTH)
                    .h(CARD_HEIGHT)
                    .rounded(WINDOW_RADIUS)
                    .shadow(SHADOW_BLUR, SHADOW_OFFSET_Y, theme::WINDOW_SHADOW),
            )
            .children(|ui| {
                ui.container(
                    Style::column()
                        .w_fill()
                        .h_fill()
                        .rounded(WINDOW_RADIUS)
                        .bg(theme::WINDOW_FRAME)
                        .px(WINDOW_SIDE_BORDER)
                        .pb(WINDOW_SIDE_BORDER)
                        .overflow_hidden(),
                )
                .children(|ui| {
                    // A thicker, brighter top edge separates the window from other windows.
                    ui.container(Style::row().w_fill().h(WINDOW_TOP_BORDER).bg(theme::ACCENT));
                    ui.container(
                        Style::column()
                            .w_fill()
                            .h_fill()
                            .bg(theme.background)
                            .overflow_hidden(),
                    )
                    .children(|ui| {
                        if title_bar::show(ui, &theme, self.save.save_error.as_deref()) {
                            self.language = cpui::i18n::language();
                        }

                        ui.container(Style::row().w_fill().h(1).bg(theme::DIVIDER));

                        let response = ConfigPanel::show(
                            ui,
                            &mut self.config,
                            &mut self.hotkey_recorder,
                            self.automation.is_active(),
                            self.hotkey_unavailable,
                        );
                        start_clicked = response.start_clicked;
                        panel_notice = response.notice;
                    });
                });
            });
        });

        if let Some(message) = panel_notice {
            self.notify(message);
        }

        let waker = ui.waker();
        if start_clicked {
            self.toggle(waker.clone(), clicker::BUTTON_START_DELAY);
        }
        self.sync_hotkey(waker.clone());
        self.persist(&waker);

        // Errors and messages share one bottom notification inside the card. It slides up from
        // the card's bottom edge, stays for six seconds and does not reserve any form space.
        notification::show(
            ui,
            &mut self.active_notification,
            &mut self.notices,
            notification::Geometry {
                left: SHADOW_PADDING,
                bottom: SHADOW_PADDING,
                width: CARD_WIDTH,
                slide: SHADOW_PADDING,
            },
        );
    }

    fn update(&mut self, app: &mut AppControl<'_>) {
        if app.windows().is_empty() {
            self.finish_active_job();
            app.quit();
            return;
        }

        let waker = app.waker();
        self.action_log.set_waker(waker.clone());
        self.drain_log_results();
        self.sync_hotkey(waker.clone());

        if let Some(report) = self.automation.poll() {
            self.handle_report(report);
            waker.wake();
        }

        let presses = self
            .hotkeys
            .as_ref()
            .map(HotkeyService::take_press_count)
            .unwrap_or(0);
        for _ in 0..presses {
            self.toggle(waker.clone(), Duration::ZERO);
        }
        self.persist(&waker);
    }
}

impl Drop for AutoMouseClick {
    fn drop(&mut self) {
        // `cpui::run` drops the app after the window closes. Cancel and record an active job
        // here even if the update loop exited before its next window check.
        self.finish_active_job();
    }
}

/// Notice shown when a job stops through Stop or cancellation.
fn stopped_notice(report: &JobReport) -> String {
    let mode = report.mode;
    if mode.uses_timing() {
        return t!("job-stopped", count = report.completed).to_string();
    }
    match mode {
        ScriptMode::Custom => t!("job-stopped-steps", count = report.completed).to_string(),
        ScriptMode::LaunchProgram => if report.launch_pending {
            t!("job-stopped-program-pending")
        } else {
            t!("job-stopped-program")
        }
        .to_string(),
        ScriptMode::LeftHold | ScriptMode::RightHold => if report.hold_pressed {
            t!("job-stopped-hold")
        } else {
            t!("job-stopped-hold-before-start")
        }
        .to_string(),
        ScriptMode::LeftClick
        | ScriptMode::RightClick
        | ScriptMode::ScrollUp
        | ScriptMode::ScrollDown => unreachable!("timing modes are handled above"),
    }
}

/// Notice shown when a job finishes normally.
fn finished_notice(mode: ScriptMode, completed: u64) -> String {
    if mode.uses_timing() {
        return t!("job-finished", count = completed).to_string();
    }
    match mode {
        ScriptMode::Custom => t!("job-finished-steps", count = completed).to_string(),
        ScriptMode::LaunchProgram => t!("job-finished-program").to_string(),
        // Defensive only: hold jobs wait until stopped and normally finish through the
        // cancelled branch above.
        ScriptMode::LeftHold | ScriptMode::RightHold => t!("job-finished-hold").to_string(),
        ScriptMode::LeftClick
        | ScriptMode::RightClick
        | ScriptMode::ScrollUp
        | ScriptMode::ScrollDown => unreachable!("timing modes are handled above"),
    }
}

/// One-line description of a job for the action log. The field names and mode values are stable
/// English keys rather than localized labels, so the log file does not change with the interface
/// language.
fn job_start_log_line(config: &ClickConfig) -> String {
    use std::fmt::Write;

    let mut line = format!("job started mode={}", config.script_mode.setting_value());
    if config.uses_timing() {
        let _ = write!(
            line,
            " interval_ms={} count={} jitter={}",
            config.interval, config.click_count, config.random_jitter
        );
    }
    match config.script_mode {
        ScriptMode::LaunchProgram => {
            let _ = write!(
                line,
                " path={}",
                action_log::quote(config.program_path.trim())
            );
        }
        ScriptMode::Custom => {
            let _ = write!(
                line,
                " script={}",
                action_log::quote(config.script_file.trim())
            );
        }
        _ => {}
    }
    if let (Some(date), Some(time)) = (config.trigger_date, config.trigger_time) {
        let _ = write!(line, " schedule=\"{date} {time}\"");
    }
    line
}

fn main() -> Result<(), cpui::Error> {
    // Picks the user's preferred available language and makes it switchable at runtime.
    i18n::translations().install();

    let settings = Settings::load();
    if let Some(language) = &settings.language {
        cpui::i18n::set_language(language);
    }

    let options = Options::new(t!("app-title").to_string())
        .size(WINDOW_WIDTH, WINDOW_HEIGHT)
        .min_size(WINDOW_WIDTH, WINDOW_HEIGHT)
        .max_size(WINDOW_WIDTH, WINDOW_HEIGHT)
        .resizable(false)
        .decorations(false)
        .transparent(true)
        .text_scale(TextScale::Fixed(1.0))
        .theme(theme::app_theme());

    cpui::run(options, AutoMouseClick::new(settings))
}
#[cfg(test)]
#[path = "main_tests.rs"]
mod tests;
