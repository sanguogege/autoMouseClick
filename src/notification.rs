//! Simple bottom-anchored status message shown inside the main window.
//!
//! One message is visible at a time for six seconds. A newer message replaces any waiting one;
//! there is no animation, queue, close button or duplicate suppression.

use std::time::Duration;

use cpui::{IconName, Style, Ui};

/// How long a message stays visible.
pub(crate) const DISPLAY_DURATION: Duration = Duration::from_secs(6);

/// Visual tone of a message: errors use the danger style, while task results use success or
/// neutral information styling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NotificationKind {
    Error,
    Success,
    Info,
}

/// One waiting message, before it becomes the active one.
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

/// Where the message sits in window logical pixels.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Geometry {
    /// Distance from the window's left edge; the card's left edge (its shadow is transparent).
    pub left: f32,
    /// Distance from the window's bottom edge; the card's bottom edge.
    pub bottom: f32,
    /// The card's width.
    pub width: f32,
}

#[derive(Debug)]
pub(crate) struct Notification {
    pub(crate) message: String,
    pub(crate) kind: NotificationKind,
    shown_at: Duration,
}

impl Notification {
    fn new(message: String, kind: NotificationKind, now: Duration) -> Self {
        Self {
            message,
            kind,
            shown_at: now,
        }
    }

    fn deadline(&self) -> Duration {
        self.shown_at + DISPLAY_DURATION
    }

    fn expired(&self, now: Duration) -> bool {
        now >= self.deadline()
    }
}

/// Draws the active message, if any, and advances its single timer.
pub(crate) fn show(
    ui: &mut Ui<'_>,
    active: &mut Option<Notification>,
    pending: &mut Option<Notice>,
    geometry: Geometry,
) {
    let now = ui.elapsed();
    if active.as_ref().is_some_and(|active| active.expired(now)) {
        *active = None;
    }
    if active.is_none()
        && let Some(notice) = pending.take()
    {
        *active = Some(Notification::new(notice.message, notice.kind, now));
    }
    let Some(notification) = active.as_ref() else {
        return;
    };
    draw(ui, &notification.message, notification.kind, geometry);
    ui.request_repaint_after(notification.deadline().saturating_sub(now));
}

fn draw(ui: &mut Ui<'_>, message: &str, kind: NotificationKind, geometry: Geometry) {
    let theme = ui.theme();
    let (icon, icon_color) = match kind {
        NotificationKind::Error => (IconName::Error, theme.danger),
        NotificationKind::Success => (IconName::Success, theme.success),
        NotificationKind::Info => (IconName::Info, theme.accent),
    };
    ui.container(
        Style::column()
            .absolute()
            .left(geometry.left)
            .bottom(geometry.bottom)
            .w(geometry.width)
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
            });
    });
}
#[cfg(test)]
#[path = "notification_tests.rs"]
mod tests;
