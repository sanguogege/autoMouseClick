use cpui::{FileDialog, IconName, Response, Sizing, Style, Ui, t};

use crate::config::{ClickConfig, Hotkey, PRESET_HOTKEYS, SCRIPT_MODES, ScriptMode, TargetField};

/// Horizontal gap between controls in a row.
const COLUMN_GAP: f32 = 8.0;
/// Shared first-column width for the interval field and hotkey select.
const FIRST_COLUMN_WIDTH: f32 = 108.0;
/// Shared second-column width: the script-mode select and the start button align to it.
const SECOND_COLUMN_WIDTH: f32 = 144.0;
/// Slot for the footer checkbox. English `Random jitter` is the wider label (~108px with its
/// box and gap); fixing the slot at 110px keeps the layout stable in both languages.
const RANDOM_JITTER_WIDTH: f32 = 110.0;
/// Fixed label-column width shared by both languages and every script mode. The widest
/// label in either language is English's `Interval-ms` (71.5px, rounded up to 72px).
/// Labels are drawn as plain left-aligned text in fixed-width containers, so changing the
/// language only changes the text, never the layout.
const LABEL_COLUMN_WIDTH: f32 = 72.0;
/// Gap between a label column and its controls.
const LABEL_GAP: f32 = 12.0;
/// Vertical gap between form rows.
const FORM_ROW_GAP: f32 = 12.0;

/// The click-task configuration form. It has no card background of its own; only the title bar
/// divider in `main` separates the form from the window header.
pub struct ConfigPanel;

impl ConfigPanel {
    /// Draws the form and returns whether its Start/Stop button was clicked this frame.
    pub fn show(
        ui: &mut Ui<'_>,
        config: &mut ClickConfig,
        running: bool,
        hotkey_unavailable: bool,
    ) -> bool {
        let theme = ui.theme();
        handle_file_dialogs(ui, config);
        let mut start_clicked = false;

        ui.container(
            Style::column()
                .w_fill()
                .gap(10)
                .px(22)
                .pt(10)
                .pb(12)
                .bg(theme.background),
        )
        .children(|ui| {
            start_clicked = show_form(ui, config, running, hotkey_unavailable);
            show_footer(ui, config);
        });
        start_clicked
    }
}

/// Consumes file-dialog results on the frame the system dialog closes.
fn handle_file_dialogs(ui: &mut Ui<'_>, config: &mut ClickConfig) {
    if let Some(path) = ui
        .file_dialog_result("script-file-dialog")
        .and_then(|paths| paths.first())
    {
        config.script_file = path.display().to_string();
    }
}

/// Draws the three form rows and returns whether the Start/Stop button was clicked.
fn show_form(
    ui: &mut Ui<'_>,
    config: &mut ClickConfig,
    running: bool,
    hotkey_unavailable: bool,
) -> bool {
    let theme = ui.theme();
    let target_field = config.target_field();
    let target_label_key = config.target_label_key();
    let uses_timing = config.uses_timing();
    let script_modes: [(ScriptMode, _); SCRIPT_MODES.len()] = std::array::from_fn(|index| {
        let mode = SCRIPT_MODES[index];
        (mode, t!(mode.label_key()))
    });
    let hotkey_options: [(Hotkey, &str); PRESET_HOTKEYS.len()] = std::array::from_fn(|index| {
        let (hotkey, _) = PRESET_HOTKEYS[index];
        (hotkey, hotkey.label())
    });
    let mut start_clicked = false;

    ui.container(Style::column().w_fill().gap(FORM_ROW_GAP))
        .children(|ui| {
            // 1. Interval + script mode (the select has no separate label).
            form_row(ui, t!("interval"), |ui| {
                ui.row()
                    .w_fill()
                    .gap(COLUMN_GAP)
                    .items_center()
                    .children(|ui| {
                        ui.number_input(&mut config.interval, 1..=3_600_000)
                            .small()
                            .no_steppers()
                            .w(FIRST_COLUMN_WIDTH)
                            .aria_label(t!("interval"))
                            // Custom scripts carry their own timing; holds do not repeat at all.
                            .disabled(!uses_timing);
                        ui.select(&mut config.script_mode, &script_modes)
                            .small()
                            .w(SECOND_COLUMN_WIDTH);
                    });
            });

            // 2. Count, hold information, or the custom-script file picker.
            form_row(ui, t!(target_label_key), |ui| match target_field {
                TargetField::Count => {
                    ui.number_input(&mut config.click_count, 1..=1_000_000)
                        .small()
                        .no_steppers()
                        .w_fill()
                        .aria_label(t!(target_label_key));
                }
                TargetField::HoldInfo => {
                    ui.row()
                        .w_fill()
                        .h(theme.control_height_sm)
                        .items_center()
                        .children(|ui| {
                            ui.text(t!("hold-until-stopped"))
                                .text_size(theme.font_size_sm)
                                .text_color(theme.muted_foreground)
                                .truncate();
                        });
                }
                TargetField::ScriptFile => file_picker(ui, &config.script_file, &SCRIPT_FILE),
            });

            // 3. Hotkey + start button. The label follows the select immediately.
            form_row(ui, t!("hotkey"), |ui| {
                ui.row()
                    .w_fill()
                    .gap(COLUMN_GAP)
                    .items_center()
                    .children(|ui| {
                        ui.select(&mut config.hotkey, &hotkey_options)
                            .small()
                            .w(FIRST_COLUMN_WIDTH)
                            .aria_label(t!("hotkey"));

                        let label = if running {
                            config.stop_button_label_when(!hotkey_unavailable)
                        } else {
                            config.start_button_label_when(!hotkey_unavailable)
                        };
                        start_clicked = ui
                            .button(label)
                            .primary()
                            .small()
                            .icon(IconName::Play)
                            .w(SECOND_COLUMN_WIDTH)
                            .clicked();
                    });
            });
        });
    start_clicked
}

/// The footer holds one line: the custom-script timing hint or the random-jitter checkbox.
fn show_footer(ui: &mut Ui<'_>, config: &mut ClickConfig) {
    let theme = ui.theme();
    let custom_script = config.script_mode == ScriptMode::Custom;
    let uses_timing = config.uses_timing();
    if custom_script {
        ui.container(Style::row().w_fill().items_center())
            .children(|ui| {
                ui.text(t!("script-timing-hint"))
                    .text_size(theme.font_size_sm)
                    .text_color(theme.muted_foreground)
                    .truncate();
            });
    } else {
        ui.container(Style::row().w(RANDOM_JITTER_WIDTH).items_center())
            .children(|ui| {
                ui.checkbox(&mut config.random_jitter, t!("random-jitter"))
                    // Jitter only affects repeated built-in actions.
                    .disabled(!uses_timing);
            });
    }
}

/// A row with a plain-text label in the shared fixed-width label column and its controls
/// beside it. This keeps every label aligned without CPUI's auto-sizing form layout.
fn form_row(ui: &mut Ui<'_>, label: impl std::fmt::Display, children: impl FnOnce(&mut Ui<'_>)) {
    let theme = ui.theme();
    ui.row()
        .w_fill()
        .gap(LABEL_GAP)
        .items_center()
        .children(|ui| {
            ui.container(Style::row().w(LABEL_COLUMN_WIDTH))
                .children(|ui| {
                    ui.text(label)
                        .text_size(theme.font_size)
                        .font_medium()
                        .text_color(theme.foreground);
                });
            ui.container(Style::column().w_fill().gap(theme.spacing * 0.75))
                .children(children);
        });
}

struct FilePickerSpec {
    dialog_key: &'static str,
    dialog_title_key: &'static str,
    empty_label_key: &'static str,
    filter_name_key: &'static str,
    extensions: &'static [&'static str],
}

const SCRIPT_FILE: FilePickerSpec = FilePickerSpec {
    dialog_key: "script-file-dialog",
    dialog_title_key: "choose-script-title",
    empty_label_key: "choose-script",
    filter_name_key: "mouseclicktool-scripts",
    extensions: &["msck"],
};

/// A full-width browse button. It shows the current selection and opens CPUI's file dialog when
/// clicked; there is no separate path text box in the row.
fn file_picker(ui: &mut Ui<'_>, value: &str, spec: &FilePickerSpec) {
    let label = if value.is_empty() {
        t!(spec.empty_label_key).to_string()
    } else {
        short_path(value)
    };
    let tooltip = (!value.is_empty()).then_some(value);
    let response = field_button(ui, &label, IconName::FolderOpen, tooltip, Sizing::FILL);
    if response.clicked() {
        let dialog = FileDialog::open_file()
            .title(t!(spec.dialog_title_key).to_string())
            .filter(t!(spec.filter_name_key).to_string(), spec.extensions)
            .filter(t!("all-files").to_string(), &["*"]);
        ui.show_file_dialog(spec.dialog_key, dialog);
    }
}

/// An outlined field button whose content is aligned to the start. A transparent
/// foreground layer provides the left-aligned icon and label; the real CPUI button underneath
/// owns hover, focus, keyboard activation and the click.
fn field_button(
    ui: &mut Ui<'_>,
    label: &str,
    icon: IconName,
    tooltip: Option<&str>,
    width: impl Into<Sizing>,
) -> Response {
    let theme = ui.theme();
    let horizontal_padding = theme.spacing * 1.25;
    let icon_gap = theme.spacing * 0.75;
    let icon_size = theme.font_size_sm + 2.0;

    ui.stack()
        .w(width)
        .h(theme.control_height_sm)
        .children(|ui| {
            let button = ui.button("").small().outline().w_fill().aria_label(label);
            let button = match tooltip {
                Some(value) => button.tooltip(value),
                None => button,
            };
            let response = button.response();

            ui.container(
                Style::row()
                    .w_fill()
                    .h_fill()
                    .px(horizontal_padding)
                    .gap(icon_gap)
                    .items_center(),
            )
            .children(|ui| {
                ui.icon(icon)
                    .size(icon_size)
                    .text_color(theme.muted_foreground);
                ui.text(label)
                    .text_size(theme.font_size_sm)
                    .text_color(theme.foreground)
                    .truncate();
            });

            response
        })
}

/// Keeps a selected path readable inside the full-width browse button.
fn short_path(path: &str) -> String {
    const MAX_CHARS: usize = 46;
    let count = path.chars().count();
    if count <= MAX_CHARS {
        return path.to_owned();
    }

    let keep = MAX_CHARS - 1;
    let head = keep / 2;
    let tail = keep - head;
    let prefix: String = path.chars().take(head).collect();
    let suffix: String = path.chars().skip(count - tail).collect();
    format!("{prefix}…{suffix}")
}
