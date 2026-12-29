use cpui::{IconName, Style, Theme, Ui, t};

use crate::i18n;
use crate::theme;

/// The language switch always reserves room for its wider label, `English`.
const LANGUAGE_SWITCH_WIDTH: f32 = 62.0;

/// A compact, app-drawn title bar with the language switch, minimize and close.
///
/// Dragging is implemented on the title area itself instead of `Container::drag_window`, so a
/// double click does not maximize the window.
///
/// Returns whether the language switch was clicked this frame.
pub fn show(ui: &mut Ui<'_>, theme: &Theme, save_error: Option<&str>) -> bool {
    let mut language_changed = false;
    ui.container(
        Style::row()
            .w_fill()
            .h(36)
            .px(12)
            .gap(8)
            .items_center()
            .bg(theme.background),
    )
    .children(|ui| {
        let (_, drag_area) = ui
            .row()
            .w_fill()
            .h_fill()
            .gap(8)
            .items_center()
            .children_with_response(|ui| {
                ui.container(
                    Style::row()
                        .w(22)
                        .h(22)
                        .bg(theme::ACCENT)
                        .rounded(7)
                        .items_center()
                        .justify_center(),
                )
                .children(|ui| {
                    ui.icon(IconName::Mouse)
                        .size(13)
                        .text_color(theme::ACCENT_FOREGROUND);
                });

                ui.text(t!("app-title"))
                    .text_size(13)
                    .font_semibold()
                    .text_color(theme.foreground);
            });
        if drag_area.pressed() {
            ui.drag_window();
        }

        ui.row().gap(2).items_center().children(|ui| {
            if let Some(error) = save_error {
                ui.icon(IconName::Alert)
                    .size(16)
                    .text_color(theme.warning)
                    .tooltip(error);
            }

            if ui
                .button(i18n::switch_label())
                .ghost()
                .small()
                .w(LANGUAGE_SWITCH_WIDTH)
                .tooltip(t!("switch-language"))
                .clicked()
            {
                ui.set_language(i18n::other_language());
                ui.set_title(t!("app-title"));
                language_changed = true;
            }

            if ui
                .button(t!("minimize"))
                .icon(IconName::Minus)
                .ghost()
                .small()
                .icon_only()
                .tooltip(t!("minimize"))
                .clicked()
            {
                ui.minimize_window();
            }

            if ui
                .button(t!("close"))
                .icon(IconName::Close)
                .ghost()
                .small()
                .icon_only()
                .tooltip(t!("close"))
                .clicked()
            {
                ui.request_close();
            }
        });
    });
    language_changed
}
