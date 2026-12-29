//! Script key names and the Windows `SendInput` wrapper for keyboard injection.
//!
//! Keys are addressed by their Windows virtual-key code so the script format stays compact and
//! independent of the active interface language. The character produced by a letter, digit or
//! punctuation key still follows the active keyboard layout, just like physical typing.

#[cfg(not(windows))]
use cpui::t;

const LETTER_NAMES: [&str; 26] = [
    "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q", "r", "s",
    "t", "u", "v", "w", "x", "y", "z",
];
const DIGIT_NAMES: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
const FUNCTION_KEY_NAMES: [&str; 24] = [
    "f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9", "f10", "f11", "f12", "f13", "f14", "f15",
    "f16", "f17", "f18", "f19", "f20", "f21", "f22", "f23", "f24",
];
const NUMPAD_NAMES: [&str; 10] = [
    "numpad0", "numpad1", "numpad2", "numpad3", "numpad4", "numpad5", "numpad6", "numpad7",
    "numpad8", "numpad9",
];

/// One key accepted by the script commands `key_down`, `key_up` and `key_press`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Key {
    virtual_key: u16,
    name: &'static str,
}

impl Key {
    const fn new(virtual_key: u16, name: &'static str) -> Self {
        Self { virtual_key, name }
    }

    pub const fn virtual_key(self) -> u16 {
        self.virtual_key
    }

    /// The canonical script token for this key, used in error messages.
    pub const fn name(self) -> &'static str {
        self.name
    }

    /// Whether Windows expects `KEYEVENTF_EXTENDEDKEY` for this key.
    pub(crate) const fn is_extended(self) -> bool {
        matches!(
            self.virtual_key,
            0x21..=0x28 // PageUp, PageDown, End, Home, arrows
                | 0x2C | 0x2D | 0x2E // PrintScreen, Insert, Delete
                | 0x5B | 0x5C | 0x5D // Left/right Windows, Apps
                | 0x6F // Numpad divide
                | 0x90 // Num Lock
                | 0xA3 | 0xA5 // Right Ctrl, Right Alt
        )
    }
}

/// Parses a case-insensitive script key name. Returns `None` for an unknown or unsupported key.
pub fn parse_key(token: &str) -> Option<Key> {
    let lower = token.to_ascii_lowercase();
    let key = match lower.as_str() {
        // Generic modifiers behave as their left-hand key on Windows, so they share one Key
        // value with the explicit `l*` spelling. This prevents a script from holding the same
        // physical modifier twice or releasing one spelling while the other is still tracked.
        "ctrl" | "control" | "lctrl" => Key::new(0xA2, "ctrl"),
        "rctrl" => Key::new(0xA3, "rctrl"),
        "alt" | "lalt" => Key::new(0xA4, "alt"),
        "ralt" => Key::new(0xA5, "ralt"),
        "shift" | "lshift" => Key::new(0xA0, "shift"),
        "rshift" => Key::new(0xA1, "rshift"),
        "win" | "lwin" => Key::new(0x5B, "win"),
        "rwin" => Key::new(0x5C, "rwin"),
        "backspace" => Key::new(0x08, "backspace"),
        "tab" => Key::new(0x09, "tab"),
        "enter" | "return" => Key::new(0x0D, "enter"),
        "esc" | "escape" => Key::new(0x1B, "esc"),
        "space" => Key::new(0x20, "space"),
        "pageup" | "pgup" => Key::new(0x21, "pageup"),
        "pagedown" | "pgdn" => Key::new(0x22, "pagedown"),
        "end" => Key::new(0x23, "end"),
        "home" => Key::new(0x24, "home"),
        "left" => Key::new(0x25, "left"),
        "up" => Key::new(0x26, "up"),
        "right" => Key::new(0x27, "right"),
        "down" => Key::new(0x28, "down"),
        "printscreen" | "prtsc" => Key::new(0x2C, "printscreen"),
        "insert" | "ins" => Key::new(0x2D, "insert"),
        "delete" | "del" => Key::new(0x2E, "delete"),
        "pause" => Key::new(0x13, "pause"),
        "capslock" | "caps" => Key::new(0x14, "capslock"),
        "numlock" | "num" => Key::new(0x90, "numlock"),
        "scrolllock" | "scroll" => Key::new(0x91, "scrolllock"),
        "apps" | "menu" => Key::new(0x5D, "apps"),
        "multiply" => Key::new(0x6A, "multiply"),
        "add" => Key::new(0x6B, "add"),
        "subtract" => Key::new(0x6D, "subtract"),
        "decimal" => Key::new(0x6E, "decimal"),
        "divide" => Key::new(0x6F, "divide"),
        "semicolon" | ";" => Key::new(0xBA, "semicolon"),
        "equals" | "=" => Key::new(0xBB, "equals"),
        "comma" | "," => Key::new(0xBC, "comma"),
        "minus" | "-" => Key::new(0xBD, "minus"),
        "period" | "." => Key::new(0xBE, "period"),
        "slash" | "/" => Key::new(0xBF, "slash"),
        "grave" | "`" => Key::new(0xC0, "grave"),
        "leftbracket" | "[" => Key::new(0xDB, "leftbracket"),
        "backslash" | "\\" => Key::new(0xDC, "backslash"),
        "rightbracket" | "]" => Key::new(0xDD, "rightbracket"),
        "apostrophe" | "'" => Key::new(0xDE, "apostrophe"),
        _ => {
            if let Some(index) = letter_index(&lower) {
                return Some(Key::new(0x41 + index as u16, LETTER_NAMES[index]));
            }
            if let Some(index) = digit_index(&lower) {
                return Some(Key::new(0x30 + index as u16, DIGIT_NAMES[index]));
            }
            if let Some(key) = prefixed_key(&lower, "f", &FUNCTION_KEY_NAMES, 0x70, 1) {
                return Some(key);
            }
            if let Some(key) = prefixed_key(&lower, "numpad", &NUMPAD_NAMES, 0x60, 0) {
                return Some(key);
            }
            return None;
        }
    };
    Some(key)
}

fn letter_index(token: &str) -> Option<usize> {
    let bytes = token.as_bytes();
    if bytes.len() == 1 && bytes[0].is_ascii_lowercase() {
        Some(usize::from(bytes[0] - b'a'))
    } else {
        None
    }
}

fn digit_index(token: &str) -> Option<usize> {
    let bytes = token.as_bytes();
    if bytes.len() == 1 && bytes[0].is_ascii_digit() {
        Some(usize::from(bytes[0] - b'0'))
    } else {
        None
    }
}

fn prefixed_key(
    token: &str,
    prefix: &str,
    names: &'static [&'static str],
    base: u16,
    first: usize,
) -> Option<Key> {
    let suffix = token.strip_prefix(prefix)?;
    let bytes = suffix.as_bytes();
    if bytes.is_empty() || bytes.len() > 2 {
        return None;
    }
    if !bytes.iter().all(u8::is_ascii_digit) || (bytes.len() > 1 && bytes[0] == b'0') {
        return None;
    }
    let number = suffix.parse::<usize>().ok()?;
    let index = number.checked_sub(first)?;
    let name = *names.get(index)?;
    Some(Key::new(base + index as u16, name))
}

/// Holds a key down. The caller must always call [`key_up`] afterwards.
pub fn key_down(key: Key) -> Result<(), String> {
    send_key(key, true)
}

/// Releases a key previously held with [`key_down`].
pub fn key_up(key: Key) -> Result<(), String> {
    send_key(key, false)
}

fn send_key(key: Key, down: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        crate::input::send(&[keyboard_input(key, down)])
    }

    #[cfg(not(windows))]
    {
        let _ = (key, down);
        Err(t!("error-keyboard-windows-only").to_string())
    }
}

#[cfg(windows)]
fn keyboard_input(key: Key, down: bool) -> windows::Win32::UI::Input::KeyboardAndMouse::INPUT {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
        KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, MapVirtualKeyW, VIRTUAL_KEY,
    };

    let mut flags = KEYBD_EVENT_FLAGS(0);
    if key.is_extended() {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if !down {
        flags |= KEYEVENTF_KEYUP;
    }
    // SAFETY: MapVirtualKeyW only translates the given virtual-key code and has no pointer
    // arguments or other preconditions.
    let scan_code = unsafe { MapVirtualKeyW(u32::from(key.virtual_key()), MAPVK_VK_TO_VSC) };
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(key.virtual_key()),
                wScan: scan_code as u16,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

#[cfg(test)]
#[path = "keyboard_input_tests.rs"]
mod tests;
