#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod clicker;
mod config;
mod config_panel;
mod hotkey;
mod hotkey_record;
mod i18n;
mod input;
mod keyboard_input;
mod mouse_input;
mod notification;
mod script;
#[cfg(test)]
mod test_support;
mod theme;
mod threading;
mod title_bar;

use cpui::{App, AppControl, Options, Style, TextScale, Ui, Waker, t};

use crate::clicker::{Automation, JobReport};
use crate::config::{ClickConfig, Hotkey, ScriptMode};
use crate::config_panel::ConfigPanel;
use crate::hotkey::HotkeyService;
use crate::hotkey_record::HotkeyRecorder;

/// The content area: the smallest size that fits the shared control grid and the widest label
/// in either language. It stays fixed when the interface language changes.
const CONTENT_WIDTH: f32 = 388.0;
const CONTENT_HEIGHT: f32 = 191.0;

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

struct AutoMouseClick {
    config: ClickConfig,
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
    /// The newest message waiting to be shown.
    pending_notice: Option<notification::Notice>,
    /// The message currently shown at the card's bottom edge.
    active_notification: Option<notification::Notification>,
}

impl AutoMouseClick {
    fn new(config: ClickConfig) -> Self {
        Self {
            config,
            automation: Automation::new(),
            hotkeys: None,
            hotkey_requested: None,
            hotkey_working: None,
            hotkey_recorder: HotkeyRecorder::default(),
            hotkey_unavailable: false,
            pending_notice: None,
            active_notification: None,
        }
    }

    fn notify(&mut self, message: impl Into<String>) {
        self.notify_kind(notification::NotificationKind::Error, message);
    }

    fn notify_kind(&mut self, kind: notification::NotificationKind, message: impl Into<String>) {
        self.pending_notice = Some(notification::Notice::new(message, kind));
    }

    /// Handles hotkey presses before collecting a completed job, so a press made while the UI
    /// still shows Stop stops that job instead of starting another one after completion.
    fn process_runtime_events(&mut self, waker: Waker, presses: usize) {
        self.sync_hotkey(waker.clone());

        for _ in 0..presses {
            self.toggle(waker.clone());
        }

        if let Some(report) = self.automation.poll() {
            self.handle_report(report);
            waker.wake();
        }
    }

    /// The button and the hotkey are the same switch: an idle app starts a job and an active
    /// app asks the worker to stop.
    fn toggle(&mut self, waker: Waker) {
        // Whether this click starts or stops the job, it also gives a hotkey that failed to
        // register earlier another chance. If it is already registered this is a no-op in
        // `sync_hotkey`.
        self.hotkey_requested = None;

        if self.automation.is_active() {
            self.automation.stop();
            waker.wake();
            return;
        }

        match self.automation.start(&self.config, waker.clone()) {
            Ok(()) => {}
            Err(error) => {
                self.notify(error);
                waker.wake();
            }
        }
    }

    /// Handles the worker's final report and shows a notice for completion, cancellation or
    /// failure.
    fn handle_report(&mut self, report: JobReport) {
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
                self.handle_hotkey_rebind_error(desired, error, restored);
                waker.wake();
            }
        }
    }

    /// Updates the form, the button label and the notice after a hotkey registration failed.
    /// `restored` is the combination the service really has registered afterwards, if any.
    fn handle_hotkey_rebind_error(
        &mut self,
        desired: Hotkey,
        error: String,
        restored: Option<Hotkey>,
    ) {
        self.hotkey_unavailable = restored.is_none();
        eprintln!("{error}");
        if let Some(restored) = restored {
            // Show the restored key again so the selection and the Start/Stop label match the
            // listener that is actually running.
            self.hotkey_working = Some(restored);
            self.config.hotkey = restored;
            self.hotkey_requested = Some(restored);
            self.notify(format!(
                "{error} {}",
                t!("hotkey-error-restored", hotkey = restored.display_label())
            ));
        } else {
            // Nothing is registered now. Keep the key the next Start/Stop click will retry
            // visible; when a previous selection exists, roll the form back to it so the
            // notice names the same key the button retries.
            if let Some(previous) = self.hotkey_working
                && previous != desired
            {
                self.config.hotkey = previous;
            }
            // Mark this selection as tried so the next frame does not immediately retry and
            // report a second error. Clicking Start or Stop, or changing the hotkey,
            // clears/updates this and retries.
            self.hotkey_requested = Some(self.config.hotkey);
            // The old fallback is no longer a working key, so a later failed selection must
            // not try to roll back to it.
            self.hotkey_working = None;
            let action = if self.automation.is_active() {
                t!("stop-without-hotkey")
            } else {
                t!("start-without-hotkey")
            }
            .to_string();
            let unavailable = t!(
                "hotkey-unavailable",
                hotkey = self.config.hotkey.display_label(),
                action = action
            )
            .to_string();
            self.notify(format!("{error} {unavailable}"));
        }
    }
}

impl App for AutoMouseClick {
    fn ui(&mut self, ui: &mut Ui<'_>) {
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
                        title_bar::show(ui, &theme);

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
            self.toggle(waker.clone());
        }
        self.sync_hotkey(waker.clone());

        // One simple status message at the card's bottom edge stays for six seconds.
        notification::show(
            ui,
            &mut self.active_notification,
            &mut self.pending_notice,
            notification::Geometry {
                left: SHADOW_PADDING,
                bottom: SHADOW_PADDING,
                width: CARD_WIDTH,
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
        let presses = self
            .hotkeys
            .as_ref()
            .map(HotkeyService::take_press_count)
            .unwrap_or(0);
        self.process_runtime_events(waker, presses);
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
        // Defensive only: hold jobs wait until stopped and normally finish through the
        // cancelled branch above.
        ScriptMode::LeftHold | ScriptMode::RightHold => t!("job-finished-hold").to_string(),
        ScriptMode::LeftClick
        | ScriptMode::RightClick
        | ScriptMode::ScrollUp
        | ScriptMode::ScrollDown => unreachable!("timing modes are handled above"),
    }
}

fn main() -> Result<(), cpui::Error> {
    // Picks the user's preferred available language and makes it switchable at runtime.
    i18n::translations().install();

    let options = Options::new(t!("app-title").to_string())
        .size(WINDOW_WIDTH, WINDOW_HEIGHT)
        .min_size(WINDOW_WIDTH, WINDOW_HEIGHT)
        .max_size(WINDOW_WIDTH, WINDOW_HEIGHT)
        .resizable(false)
        .decorations(false)
        .transparent(true)
        .text_scale(TextScale::Fixed(1.0))
        .theme(theme::app_theme());

    cpui::run(options, AutoMouseClick::new(ClickConfig::default()))
}
#[cfg(test)]
#[path = "main_tests.rs"]
mod tests;
