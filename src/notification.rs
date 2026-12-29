//! Bottom-anchored notifications shown inside the main window.
//!
//! They replace the framework toast so every message has the width and horizontal position of
//! the app card, slides up from its bottom edge, closes after six seconds and has a visible
//! close button in its top-right corner.

use std::collections::VecDeque;
use std::time::Duration;

use cpui::{IconName, Style, Ui, t};

/// How long a notification stays fully visible before it starts closing.
pub(crate) const DISPLAY_DURATION: Duration = Duration::from_secs(6);
const ENTER_DURATION: Duration = Duration::from_millis(160);
const EXIT_DURATION: Duration = Duration::from_millis(140);
const ANIMATION_FRAME: Duration = Duration::from_millis(16);

/// Visual tone of a notification: errors use the danger style, while task results use success or
/// neutral information styling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NotificationKind {
    Error,
    Success,
    Info,
}

/// One queued notification, before it becomes the active one.
#[derive(Debug)]
pub(crate) struct Notice {
    pub(crate) message: String,
    pub(crate) kind: NotificationKind,
}

impl Notice {
    pub(crate) fn new(message: impl Into<String>, kind: NotificationKind) -> Self {
        Self {
            message: message.into(),
            kind,
        }
    }
}

/// Where the notification sits in window logical pixels.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Geometry {
    /// Distance from the window's left edge; the card's left edge (its shadow is transparent).
    pub left: f32,
    /// Distance from the window's bottom edge; the card's bottom edge.
    pub bottom: f32,
    /// The card's width.
    pub width: f32,
    /// How far below its resting position the notification starts and ends its animation.
    pub slide: f32,
}

#[derive(Debug)]
pub(crate) struct Notification {
    pub(crate) message: String,
    pub(crate) kind: NotificationKind,
    shown_at: Duration,
    closing_at: Option<Duration>,
}

#[derive(Debug, Clone, Copy)]
struct Motion {
    /// Positive values move the notification downward, out of the card.
    offset: f32,
    opacity: f32,
    animating: bool,
}

impl Notification {
    fn new(message: String, kind: NotificationKind, now: Duration) -> Self {
        Self {
            message,
            kind,
            shown_at: now,
            closing_at: None,
        }
    }

    fn deadline(&self) -> Duration {
        self.shown_at + DISPLAY_DURATION
    }

    fn advance(&mut self, now: Duration) {
        if self.closing_at.is_none() && now >= self.deadline() {
            // Start closing exactly at the deadline even if this frame arrives a little late.
            self.closing_at = Some(self.deadline());
        }
    }

    fn closing(&self) -> bool {
        self.closing_at.is_some()
    }

    fn finished(&self, now: Duration) -> bool {
        self.closing_at
            .is_some_and(|start| now.saturating_sub(start) >= EXIT_DURATION)
    }

    fn motion(&self, now: Duration, slide: f32) -> Motion {
        if let Some(start) = self.closing_at {
            let elapsed = now.saturating_sub(start);
            let progress = (elapsed.as_secs_f32() / EXIT_DURATION.as_secs_f32()).min(1.0);
            let eased = progress * progress;
            Motion {
                offset: slide * eased,
                opacity: 1.0 - eased,
                animating: progress < 1.0,
            }
        } else {
            let elapsed = now.saturating_sub(self.shown_at);
            let progress = (elapsed.as_secs_f32() / ENTER_DURATION.as_secs_f32()).min(1.0);
            let eased = 1.0 - (1.0 - progress).powi(3);
            Motion {
                offset: slide * (1.0 - eased),
                opacity: eased,
                animating: progress < 1.0,
            }
        }
    }
}

/// Draws the active notification, if any, and advances its timers.
///
/// `pending` holds messages in arrival order. One is shown at a time; the next starts when the
/// current one has faded out after its deadline or after its close button was clicked.
pub(crate) fn show(
    ui: &mut Ui<'_>,
    active: &mut Option<Notification>,
    pending: &mut VecDeque<Notice>,
    geometry: Geometry,
) {
    let now = ui.elapsed();
    loop {
        if active.is_none() {
            let Some(notice) = pending.pop_front() else {
                return;
            };
            *active = Some(Notification::new(notice.message, notice.kind, now));
        }
        let notification = active.as_mut().expect("just promoted a notification");
        notification.advance(now);
        if notification.finished(now) {
            *active = None;
            continue;
        }

        let motion = notification.motion(now, geometry.slide);
        let dismissed = draw(
            ui,
            &notification.message,
            notification.kind,
            motion,
            geometry,
        );
        if dismissed && !notification.closing() {
            // The fade-out starts on the next frame, so the click is visible before it leaves.
            notification.closing_at = Some(now);
        }
        if notification.closing() || motion.animating {
            ui.request_repaint_after(ANIMATION_FRAME);
        } else {
            ui.request_repaint_after(notification.deadline().saturating_sub(now));
        }
        return;
    }
}

fn draw(
    ui: &mut Ui<'_>,
    message: &str,
    kind: NotificationKind,
    motion: Motion,
    geometry: Geometry,
) -> bool {
    let theme = ui.theme();
    let (icon, icon_color) = match kind {
        NotificationKind::Error => (IconName::Error, theme.danger),
        NotificationKind::Success => (IconName::Success, theme.success),
        NotificationKind::Info => (IconName::Info, theme.accent),
    };
    let mut dismissed = false;
    ui.container(
        Style::column()
            .absolute()
            .left(geometry.left)
            .bottom(geometry.bottom)
            .offset(0.0, motion.offset)
            .w(geometry.width)
            .opacity(motion.opacity)
            .bg(theme.surface)
            .border(1, theme.border)
            .rounded(theme.radius_lg)
            .shadow(16, 4, theme.shadow),
    )
    .children(|ui| {
        ui.row()
            .w_fill()
            .items_start()
            .gap(10)
            .px(14)
            .py(11)
            .children(|ui| {
                ui.icon(icon).size(18).text_color(icon_color);
                ui.container(Style::column().w_fill()).children(|ui| {
                    ui.text(message)
                        .text_size(theme.font_size)
                        .text_color(theme.foreground);
                });
                if ui
                    .button(t!("close"))
                    .icon(IconName::Close)
                    .ghost()
                    .small()
                    .icon_only()
                    .tooltip(t!("close"))
                    .clicked()
                {
                    dismissed = true;
                }
            });
    });
    dismissed
}
#[cfg(test)]
#[path = "notification_tests.rs"]
mod tests;
