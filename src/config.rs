use std::fmt;

use cpui::{Key, t};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptMode {
    LeftClick,
    RightClick,
    LeftHold,
    RightHold,
    ScrollUp,
    ScrollDown,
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
            Self::Custom => "mode-custom",
        }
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
pub const SCRIPT_MODES: [ScriptMode; 7] = [
    ScriptMode::LeftClick,
    ScriptMode::RightClick,
    ScriptMode::LeftHold,
    ScriptMode::RightHold,
    ScriptMode::ScrollUp,
    ScriptMode::ScrollDown,
    ScriptMode::Custom,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetField {
    Count,
    HoldInfo,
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

/// Main keys a custom global hotkey can use. Escape and modifier keys are intentionally excluded
/// so the recorder cannot save a combination that would collide with escaping or modifiers.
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

/// Single source of truth for named keys: cpui key, Windows virtual key and fallback label.
/// Editing aliases, Escape (reserved for cancelling) and actions are intentionally absent.
const NAMED_KEYS: [(Key, u16, &str); 26] = [
    (Key::Backspace, 0x08, "Backspace"),
    (Key::Tab, 0x09, "Tab"),
    (Key::Enter, 0x0D, "Enter"),
    (Key::Space, 0x20, "Space"),
    (Key::PageUp, 0x21, "PageUp"),
    (Key::PageDown, 0x22, "PageDown"),
    (Key::End, 0x23, "End"),
    (Key::Home, 0x24, "Home"),
    (Key::Left, 0x25, "Left"),
    (Key::Up, 0x26, "Up"),
    (Key::Right, 0x27, "Right"),
    (Key::Down, 0x28, "Down"),
    (Key::Insert, 0x2D, "Insert"),
    (Key::Delete, 0x2E, "Delete"),
    (Key::F1, 0x70, "F1"),
    (Key::F2, 0x71, "F2"),
    (Key::F3, 0x72, "F3"),
    (Key::F4, 0x73, "F4"),
    (Key::F5, 0x74, "F5"),
    (Key::F6, 0x75, "F6"),
    (Key::F7, 0x76, "F7"),
    (Key::F8, 0x77, "F8"),
    (Key::F9, 0x78, "F9"),
    (Key::F10, 0x79, "F10"),
    (Key::F11, 0x7A, "F11"),
    (Key::F12, 0x7B, "F12"),
];

fn named_key_name(key: Key) -> Option<&'static str> {
    NAMED_KEYS
        .iter()
        .find_map(|(named, _, name)| (*named == key).then_some(*name))
}

fn fallback_key_name(virtual_key: u16) -> String {
    if let Some((_, _, name)) = NAMED_KEYS.iter().find(|(_, vk, _)| *vk == virtual_key) {
        return (*name).to_owned();
    }
    match virtual_key {
        // Main-row letters and digits use the character's ASCII code as their virtual key.
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(u32::from(virtual_key))
            .map_or_else(|| format!("VK_{virtual_key:02X}"), |key| key.to_string()),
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
    NAMED_KEYS
        .iter()
        .find_map(|(named, virtual_key, _)| (*named == key).then_some(*virtual_key))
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

/// Single source of truth for the fixed presets: enum value and cpui key. Virtual keys and
/// display labels come from [`NAMED_KEYS`] so each key is described in one place.
pub(crate) const PRESET_HOTKEYS: [(Hotkey, Key); 14] = [
    (Hotkey::F1, Key::F1),
    (Hotkey::F2, Key::F2),
    (Hotkey::F3, Key::F3),
    (Hotkey::F4, Key::F4),
    (Hotkey::F5, Key::F5),
    (Hotkey::F6, Key::F6),
    (Hotkey::F7, Key::F7),
    (Hotkey::F8, Key::F8),
    (Hotkey::F9, Key::F9),
    (Hotkey::F10, Key::F10),
    (Hotkey::F11, Key::F11),
    (Hotkey::F12, Key::F12),
    (Hotkey::Home, Key::Home),
    (Hotkey::End, Key::End),
];

impl Hotkey {
    fn preset_key(self) -> Option<Key> {
        PRESET_HOTKEYS
            .iter()
            .find_map(|(hotkey, key)| (*hotkey == self).then_some(*key))
    }

    /// Label of the fixed preset keys. Custom combinations are labelled by their [`KeyCombo`].
    pub fn label(self) -> &'static str {
        self.preset_key()
            .and_then(named_key_name)
            .unwrap_or("Custom")
    }

    /// The key sent to `RegisterHotKey`, or `None` while a recording is in progress.
    pub fn key_combo(self) -> Option<KeyCombo> {
        match self {
            Self::Custom(combo) => Some(combo),
            Self::RecordCustom => None,
            preset => Some(KeyCombo {
                ctrl: false,
                alt: false,
                shift: false,
                virtual_key: named_key_virtual_key(preset.preset_key()?)?,
            }),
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
            .find_map(|(hotkey, key)| {
                (named_key_virtual_key(key) == Some(combo.virtual_key)).then_some(hotkey)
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
    pub click_count: u32,
    pub script_file: String,
    pub hotkey: Hotkey,
    pub random_jitter: bool,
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
            ScriptMode::Custom => TargetField::ScriptFile,
        }
    }

    pub const fn target_label_key(&self) -> &'static str {
        match self.target_field() {
            TargetField::Count => "click-count",
            TargetField::HoldInfo => "hold-behavior",
            TargetField::ScriptFile => "script-file",
        }
    }

    /// Whether the mode uses the interval between repeated actions.
    pub const fn uses_timing(&self) -> bool {
        self.script_mode.uses_timing()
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
}

impl Default for ClickConfig {
    fn default() -> Self {
        Self {
            interval: 500,
            script_mode: ScriptMode::LeftClick,
            click_count: 1000,
            script_file: String::new(),
            hotkey: Hotkey::F1,
            random_jitter: true,
        }
    }
}
#[cfg(test)]
#[path = "config_tests.rs"]
mod tests;
