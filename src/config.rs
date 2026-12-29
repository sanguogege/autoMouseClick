use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use cpui::{Date, Key, Time, t};

use crate::clock::LocalNow;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptMode {
    LeftClick,
    RightClick,
    LeftHold,
    RightHold,
    ScrollUp,
    ScrollDown,
    LaunchProgram,
    Custom,
}

impl ScriptMode {
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::LeftClick => "mode-left-click",
            Self::RightClick => "mode-right-click",
            Self::LeftHold => "mode-left-hold",
            Self::RightHold => "mode-right-hold",
            Self::ScrollUp => "mode-scroll-up",
            Self::ScrollDown => "mode-scroll-down",
            Self::LaunchProgram => "mode-launch-program",
            Self::Custom => "mode-custom",
        }
    }

    pub(crate) const fn setting_value(self) -> &'static str {
        match self {
            Self::LeftClick => "left-click",
            Self::RightClick => "right-click",
            Self::LeftHold => "left-hold",
            Self::RightHold => "right-hold",
            Self::ScrollUp => "scroll-up",
            Self::ScrollDown => "scroll-down",
            Self::LaunchProgram => "launch-program",
            Self::Custom => "custom",
        }
    }

    fn from_setting_value(value: &str) -> Option<Self> {
        SCRIPT_MODES
            .into_iter()
            .find(|mode| mode.setting_value() == value)
    }

    /// Whether the mode repeats an action and therefore uses the interval and jitter settings.
    pub const fn uses_timing(self) -> bool {
        matches!(
            self,
            Self::LeftClick | Self::RightClick | Self::ScrollUp | Self::ScrollDown
        )
    }
}

/// Every choice, in the order shown in the script-mode select.
pub const SCRIPT_MODES: [ScriptMode; 8] = [
    ScriptMode::LeftClick,
    ScriptMode::RightClick,
    ScriptMode::LeftHold,
    ScriptMode::RightHold,
    ScriptMode::ScrollUp,
    ScriptMode::ScrollDown,
    ScriptMode::LaunchProgram,
    ScriptMode::Custom,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetField {
    Count,
    HoldInfo,
    ProgramPath,
    ScriptFile,
}

/// A keyboard combination that can be given to Windows' `RegisterHotKey`.
///
/// `virtual_key` is the Windows virtual-key code, so the value is independent of how the
/// combination is shown in the current interface language.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyCombo {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub virtual_key: u16,
}

impl KeyCombo {
    /// Custom combinations must include Ctrl or Alt and use a supported non-modifier main key.
    /// This keeps a combo from capturing ordinary typing (such as Shift+K or a bare letter).
    pub(crate) fn is_valid(self) -> bool {
        (self.ctrl || self.alt) && is_supported_hotkey_key(self.virtual_key)
    }
}

/// Main keys a custom global hotkey can use. Escape and modifier keys are intentionally excluded;
/// the recorder and the settings parser share this set so a hand-edited file cannot register a
/// combination the recorder would refuse.
pub(crate) fn is_supported_hotkey_key(virtual_key: u16) -> bool {
    matches!(
        virtual_key,
        0x08 | 0x09 | 0x0D | 0x20 | 0x21..=0x28 | 0x2D | 0x2E
            | 0x30..=0x39
            | 0x41..=0x5A
            | 0x70..=0x7B
            | 0xBA..=0xC0
            | 0xDB..=0xDE
    )
}

impl fmt::Display for KeyCombo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.ctrl {
            f.write_str("Ctrl+")?;
        }
        if self.alt {
            f.write_str("Alt+")?;
        }
        if self.shift {
            f.write_str("Shift+")?;
        }
        f.write_str(&key_name(self.virtual_key))
    }
}

/// Human-readable name for a virtual key, following the active keyboard layout on Windows.
fn key_name(virtual_key: u16) -> String {
    #[cfg(windows)]
    if let Some(name) = windows_key_name(virtual_key) {
        return name;
    }
    fallback_key_name(virtual_key)
}

#[cfg(windows)]
fn windows_key_name(virtual_key: u16) -> Option<String> {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyNameTextW, MAPVK_VK_TO_VSC, MapVirtualKeyW,
    };

    // SAFETY: MapVirtualKeyW takes plain integer arguments and has no preconditions.
    let scan = unsafe { MapVirtualKeyW(u32::from(virtual_key), MAPVK_VK_TO_VSC) };
    if scan == 0 {
        return None;
    }
    let extended = matches!(
        virtual_key,
        0x21..=0x28 | 0x2D | 0x2E | 0x90 | 0x91 | 0xA3 | 0xA5
    );
    let lparam = (scan << 16) | if extended { 1 << 24 } else { 0 };
    let mut buffer = [0u16; 32];
    // SAFETY: `buffer` is a valid mutable slice for the duration of the call.
    let len = unsafe { GetKeyNameTextW(lparam as i32, &mut buffer) };
    if len <= 0 {
        return None;
    }
    let len = (len as usize).min(buffer.len());
    let name = String::from_utf16_lossy(&buffer[..len]);
    (!name.is_empty()).then_some(name)
}

fn fallback_key_name(virtual_key: u16) -> String {
    match virtual_key {
        0x08 => "Backspace".to_owned(),
        0x09 => "Tab".to_owned(),
        0x0D => "Enter".to_owned(),
        0x20 => "Space".to_owned(),
        0x21 => "PageUp".to_owned(),
        0x22 => "PageDown".to_owned(),
        0x23 => "End".to_owned(),
        0x24 => "Home".to_owned(),
        0x25 => "Left".to_owned(),
        0x26 => "Up".to_owned(),
        0x27 => "Right".to_owned(),
        0x28 => "Down".to_owned(),
        0x2D => "Insert".to_owned(),
        0x2E => "Delete".to_owned(),
        // Main-row letters and digits use the character's ASCII code as their virtual key.
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(u32::from(virtual_key))
            .map_or_else(|| format!("VK_{virtual_key:02X}"), |key| key.to_string()),
        0x70..=0x7B => format!("F{}", virtual_key - 0x6F),
        // Punctuation keys (US layout names; Windows keys remain layout independent).
        0xBA => ";".to_owned(),
        0xBB => "=".to_owned(),
        0xBC => ",".to_owned(),
        0xBD => "-".to_owned(),
        0xBE => ".".to_owned(),
        0xBF => "/".to_owned(),
        0xC0 => "`".to_owned(),
        0xDB => "[".to_owned(),
        0xDC => "\\".to_owned(),
        0xDD => "]".to_owned(),
        0xDE => "'".to_owned(),
        other => format!("VK_{other:02X}"),
    }
}

/// Single source of truth for the named keys the recorder, presets and settings share.
pub(crate) fn named_key_virtual_key(key: Key) -> Option<u16> {
    Some(match key {
        Key::Backspace => 0x08,
        Key::Tab => 0x09,
        Key::Enter => 0x0D,
        Key::Space => 0x20,
        Key::PageUp => 0x21,
        Key::PageDown => 0x22,
        Key::End => 0x23,
        Key::Home => 0x24,
        Key::Left => 0x25,
        Key::Up => 0x26,
        Key::Right => 0x27,
        Key::Down => 0x28,
        Key::Insert => 0x2D,
        Key::Delete => 0x2E,
        Key::F1 => 0x70,
        Key::F2 => 0x71,
        Key::F3 => 0x72,
        Key::F4 => 0x73,
        Key::F5 => 0x74,
        Key::F6 => 0x75,
        Key::F7 => 0x76,
        Key::F8 => 0x77,
        Key::F9 => 0x78,
        Key::F10 => 0x79,
        Key::F11 => 0x7A,
        Key::F12 => 0x7B,
        // Editing aliases, Escape (reserved for cancelling) and actions have no place in a
        // global keyboard hotkey.
        _ => return None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hotkey {
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    F12,
    Home,
    End,
    /// A combination recorded by the user, for example Ctrl+Alt+K.
    Custom(KeyCombo),
    /// Sentinel shown only while the select is in its recording state. It is never registered;
    /// a successful recording turns it into [`Hotkey::Custom`] and cancelling restores the
    /// previous choice.
    RecordCustom,
}

/// Single source of truth for the fixed presets: their enum value, display label and virtual key.
pub(crate) const PRESET_HOTKEYS: [(Hotkey, &str, u16); 14] = [
    (Hotkey::F1, "F1", 0x70),
    (Hotkey::F2, "F2", 0x71),
    (Hotkey::F3, "F3", 0x72),
    (Hotkey::F4, "F4", 0x73),
    (Hotkey::F5, "F5", 0x74),
    (Hotkey::F6, "F6", 0x75),
    (Hotkey::F7, "F7", 0x76),
    (Hotkey::F8, "F8", 0x77),
    (Hotkey::F9, "F9", 0x78),
    (Hotkey::F10, "F10", 0x79),
    (Hotkey::F11, "F11", 0x7A),
    (Hotkey::F12, "F12", 0x7B),
    (Hotkey::Home, "Home", 0x24),
    (Hotkey::End, "End", 0x23),
];

impl Hotkey {
    /// Label of the fixed preset keys. Custom combinations are labelled by their [`KeyCombo`].
    pub fn label(self) -> &'static str {
        match self {
            Self::Custom(_) | Self::RecordCustom => "Custom",
            preset => PRESET_HOTKEYS
                .into_iter()
                .find_map(|(hotkey, label, _)| (hotkey == preset).then_some(label))
                .unwrap_or("Custom"),
        }
    }

    /// The key sent to `RegisterHotKey`, or `None` while a recording is in progress.
    pub fn key_combo(self) -> Option<KeyCombo> {
        match self {
            Self::Custom(combo) => Some(combo),
            Self::RecordCustom => None,
            preset => {
                let (_, _, virtual_key) = PRESET_HOTKEYS
                    .into_iter()
                    .find(|(hotkey, _, _)| *hotkey == preset)?;
                Some(KeyCombo {
                    ctrl: false,
                    alt: false,
                    shift: false,
                    virtual_key,
                })
            }
        }
    }

    /// The selection matching a registered combination: a fixed preset when one uses the same
    /// key, otherwise a recorded custom combination.
    pub fn from_combo(combo: KeyCombo) -> Self {
        if combo.ctrl || combo.alt || combo.shift {
            return Self::Custom(combo);
        }
        PRESET_HOTKEYS
            .into_iter()
            .find_map(|(hotkey, _, virtual_key)| {
                (combo.virtual_key == virtual_key).then_some(hotkey)
            })
            .unwrap_or(Self::Custom(combo))
    }

    /// The text used in the Start/Stop button. For a recorded combination this is the
    /// combination itself, e.g. `Ctrl+Alt+K`.
    pub fn display_label(self) -> String {
        match self {
            Self::Custom(combo) => combo.to_string(),
            Self::RecordCustom => t!("hotkey-custom").to_string(),
            preset => preset.label().to_owned(),
        }
    }
}

/// The values shown in the configuration panel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClickConfig {
    pub interval: u32,
    pub script_mode: ScriptMode,
    pub trigger_date: Option<Date>,
    pub trigger_time: Option<Time>,
    pub click_count: u32,
    pub program_path: String,
    pub script_file: String,
    pub hotkey: Hotkey,
    pub random_jitter: bool,
    pub log: bool,
}

impl ClickConfig {
    /// Which field takes the third row for the selected script mode.
    pub const fn target_field(&self) -> TargetField {
        match self.script_mode {
            ScriptMode::LeftClick
            | ScriptMode::RightClick
            | ScriptMode::ScrollUp
            | ScriptMode::ScrollDown => TargetField::Count,
            ScriptMode::LeftHold | ScriptMode::RightHold => TargetField::HoldInfo,
            ScriptMode::LaunchProgram => TargetField::ProgramPath,
            ScriptMode::Custom => TargetField::ScriptFile,
        }
    }

    pub const fn target_label_key(&self) -> &'static str {
        match self.target_field() {
            TargetField::Count => "click-count",
            TargetField::HoldInfo => "hold-behavior",
            TargetField::ProgramPath => "program-path",
            TargetField::ScriptFile => "script-file",
        }
    }

    /// Whether the mode uses the interval between repeated actions.
    pub const fn uses_timing(&self) -> bool {
        self.script_mode.uses_timing()
    }

    /// Whether the settings that are actually written to disk match. The trigger date/time is
    /// deliberately excluded because every launch starts with the startup time.
    fn same_persisted(&self, other: &Self) -> bool {
        self.interval == other.interval
            && self.script_mode == other.script_mode
            && self.click_count == other.click_count
            && self.program_path == other.program_path
            && self.script_file == other.script_file
            && self.hotkey == other.hotkey
            && self.random_jitter == other.random_jitter
            && self.log == other.log
    }

    /// The Start button omits the hotkey suffix while that hotkey is not actually registered.
    pub fn start_button_label_when(&self, hotkey_available: bool) -> String {
        if hotkey_available {
            t!("start", hotkey = self.hotkey.display_label()).to_string()
        } else {
            t!("start-without-hotkey").to_string()
        }
    }

    pub fn stop_button_label_when(&self, hotkey_available: bool) -> String {
        if hotkey_available {
            t!("stop", hotkey = self.hotkey.display_label()).to_string()
        } else {
            t!("stop-without-hotkey").to_string()
        }
    }

    /// Defaults for a fresh launch. The trigger starts at the program's startup time, so a
    /// new job starts immediately unless the user schedules a later date or time.
    fn defaults_with_now(now: Option<LocalNow>) -> Self {
        let (trigger_date, trigger_time) = now.map_or((None, None), |now| {
            (
                Date::new(now.year, now.month, now.day),
                Time::new(now.hour, now.minute),
            )
        });
        Self {
            interval: 500,
            script_mode: ScriptMode::LeftClick,
            trigger_date,
            trigger_time,
            click_count: 1000,
            program_path: String::new(),
            script_file: String::new(),
            hotkey: Hotkey::F1,
            random_jitter: true,
            log: false,
        }
    }
}

impl Default for ClickConfig {
    fn default() -> Self {
        Self::defaults_with_now(crate::clock::local_now())
    }
}

/// Everything persisted between launches. The trigger date/time is deliberately not saved:
/// each launch starts with the startup time, and the user can schedule a later one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub config: ClickConfig,
    pub language: Option<String>,
}

impl Settings {
    /// Compares the persisted values against a config and language without cloning either.
    pub fn matches_persisted(&self, config: &ClickConfig, language: Option<&str>) -> bool {
        self.language.as_deref() == language && self.config.same_persisted(config)
    }

    /// Fills in the active interface language when an existing file had no language entry, so a
    /// first launch does not immediately rewrite the file just to record the fallback language.
    pub fn with_active_language(mut self) -> Self {
        if self.language.is_none() {
            self.language = cpui::i18n::language();
        }
        self
    }

    pub fn file_path() -> PathBuf {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from))
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
            .unwrap_or_else(std::env::temp_dir);
        base.join("autoMouseClick").join("settings.ini")
    }

    pub fn load() -> Self {
        Self::load_from(&Self::file_path())
    }

    /// Reads settings, falling back to defaults for a missing file or invalid entries.
    pub fn load_from(path: &Path) -> Self {
        let mut settings = Self {
            config: ClickConfig::default(),
            language: None,
        };
        let Ok(text) = fs::read_to_string(path) else {
            return settings;
        };
        // Windows editors may save UTF-8 with a byte-order mark; it is not part of the first key.
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        for raw_line in text.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            settings.apply(key.trim(), value);
        }
        settings
    }

    pub fn save_to(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let text = self.to_text();
        let temporary = path.with_extension("ini.tmp");
        if let Err(error) = fs::write(&temporary, text) {
            let _ = fs::remove_file(&temporary);
            return Err(error);
        }
        if let Err(error) = fs::rename(&temporary, path) {
            // Never replace a good settings file with a non-atomic copy. Keep its previous
            // contents intact, remove this attempt's temporary file and report the failure so
            // the caller can retry.
            let _ = fs::remove_file(&temporary);
            return Err(error);
        }
        Ok(())
    }

    fn apply(&mut self, key: &str, value: &str) {
        let value = value.trim();
        match key {
            "interval" => {
                if let Ok(interval) = value.parse::<u32>()
                    && (1..=3_600_000).contains(&interval)
                {
                    self.config.interval = interval;
                }
            }
            "script_mode" => {
                if let Some(mode) = ScriptMode::from_setting_value(value) {
                    self.config.script_mode = mode;
                }
            }
            "click_count" => {
                if let Ok(count) = value.parse::<u32>()
                    && (1..=1_000_000).contains(&count)
                {
                    self.config.click_count = count;
                }
            }
            "program_path" => self.config.program_path = unescape_value(value),
            "script_file" => self.config.script_file = unescape_value(value),
            "hotkey" => {
                if let Some(hotkey) = parse_hotkey(value) {
                    self.config.hotkey = hotkey;
                }
            }
            "random_jitter" => {
                if let Ok(enabled) = value.parse::<bool>() {
                    self.config.random_jitter = enabled;
                }
            }
            "log" => {
                if let Ok(enabled) = value.parse::<bool>() {
                    self.config.log = enabled;
                }
            }
            "language" => {
                let language = unescape_value(value);
                if !language.is_empty() {
                    self.language = Some(language);
                }
            }
            _ => {}
        }
    }

    fn to_text(&self) -> String {
        let config = &self.config;
        let mut lines = vec![
            format!("interval={}", config.interval),
            format!("script_mode={}", config.script_mode.setting_value()),
            format!("click_count={}", config.click_count),
            format!("program_path={}", escape_value(&config.program_path)),
            format!("script_file={}", escape_value(&config.script_file)),
            format!("hotkey={}", hotkey_setting(config.hotkey)),
            format!("random_jitter={}", config.random_jitter),
            format!("log={}", config.log),
        ];
        if let Some(language) = &self.language {
            lines.push(format!("language={}", escape_value(language)));
        }
        lines.join("\n") + "\n"
    }
}

fn hotkey_setting(hotkey: Hotkey) -> String {
    match hotkey {
        Hotkey::Custom(combo) => format!(
            "Custom:{}:{}:{}:{}",
            u8::from(combo.ctrl),
            u8::from(combo.alt),
            u8::from(combo.shift),
            combo.virtual_key
        ),
        Hotkey::RecordCustom => "F1".to_owned(),
        preset => preset.label().to_owned(),
    }
}

fn parse_hotkey(value: &str) -> Option<Hotkey> {
    if let Some((preset, _, _)) = PRESET_HOTKEYS
        .into_iter()
        .find(|(_, label, _)| *label == value)
    {
        return Some(preset);
    }
    let rest = value.strip_prefix("Custom:")?;
    let mut parts = rest.split(':');
    let ctrl = parse_flag(parts.next()?)?;
    let alt = parse_flag(parts.next()?)?;
    let shift = parse_flag(parts.next()?)?;
    let virtual_key = parts.next()?.parse::<u16>().ok()?;
    if parts.next().is_some() {
        return None;
    }
    let combo = KeyCombo {
        ctrl,
        alt,
        shift,
        virtual_key,
    };
    combo.is_valid().then_some(Hotkey::Custom(combo))
}

fn parse_flag(value: &str) -> Option<bool> {
    match value {
        "0" => Some(false),
        "1" => Some(true),
        _ => None,
    }
}

fn escape_value(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            other => escaped.push(other),
        }
    }
    escaped
}

fn unescape_value(text: &str) -> String {
    let mut unescaped = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            unescaped.push(ch);
            continue;
        }
        match chars.next() {
            Some('n') => unescaped.push('\n'),
            Some('r') => unescaped.push('\r'),
            Some('\\') => unescaped.push('\\'),
            Some(other) => {
                unescaped.push('\\');
                unescaped.push(other);
            }
            None => unescaped.push('\\'),
        }
    }
    unescaped
}
#[cfg(test)]
#[path = "config_tests.rs"]
mod tests;
