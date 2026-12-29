use super::*;

#[test]
fn parses_letters_digits_function_keys_and_numpad_keys() {
    assert_eq!(parse_key("a").unwrap(), Key::new(0x41, "a"));
    assert_eq!(parse_key("Z").unwrap(), Key::new(0x5A, "z"));
    assert_eq!(parse_key("0").unwrap(), Key::new(0x30, "0"));
    assert_eq!(parse_key("9").unwrap(), Key::new(0x39, "9"));
    assert_eq!(parse_key("F1").unwrap(), Key::new(0x70, "f1"));
    assert_eq!(parse_key("f24").unwrap(), Key::new(0x87, "f24"));
    assert_eq!(parse_key("numpad0").unwrap(), Key::new(0x60, "numpad0"));
    assert!(parse_key("numpad").is_none());
    assert_eq!(parse_key("numpad9").unwrap(), Key::new(0x69, "numpad9"));
}

#[test]
fn parses_named_aliases_and_punctuation() {
    assert_eq!(parse_key("Control").unwrap(), Key::new(0xA2, "ctrl"));
    assert_eq!(parse_key("escape").unwrap(), Key::new(0x1B, "esc"));
    assert_eq!(parse_key("RETURN").unwrap(), Key::new(0x0D, "enter"));
    assert_eq!(parse_key("pgdn").unwrap(), Key::new(0x22, "pagedown"));
    assert_eq!(parse_key(";").unwrap(), Key::new(0xBA, "semicolon"));
    assert_eq!(parse_key("semicolon").unwrap(), Key::new(0xBA, "semicolon"));
    assert_eq!(parse_key("\\").unwrap(), Key::new(0xDC, "backslash"));
    assert_eq!(parse_key("'").unwrap(), Key::new(0xDE, "apostrophe"));
    assert_eq!(parse_key("not-a-key"), None);
    assert_eq!(parse_key("f25"), None);
    assert_eq!(parse_key("numpad10"), None);
}

#[test]
fn generic_modifiers_share_the_left_hand_key_identity() {
    for (generic, left) in [
        ("ctrl", "lctrl"),
        ("control", "lctrl"),
        ("alt", "lalt"),
        ("shift", "lshift"),
        ("win", "lwin"),
    ] {
        assert_eq!(
            parse_key(generic).unwrap(),
            parse_key(left).unwrap(),
            "{generic}"
        );
    }
    assert_ne!(parse_key("ctrl").unwrap(), parse_key("rctrl").unwrap());
    assert_ne!(parse_key("alt").unwrap(), parse_key("ralt").unwrap());
    assert_ne!(parse_key("shift").unwrap(), parse_key("rshift").unwrap());
    assert_ne!(parse_key("win").unwrap(), parse_key("rwin").unwrap());
}

#[test]
fn extended_keys_are_marked_for_send_input() {
    for name in [
        "left",
        "up",
        "right",
        "down",
        "insert",
        "delete",
        "printscreen",
        "lwin",
        "rwin",
        "apps",
        "numlock",
        "divide",
        "rctrl",
        "ralt",
    ] {
        assert!(parse_key(name).unwrap().is_extended(), "{name}");
    }
    for name in [
        "a",
        "enter",
        "ctrl",
        "shift",
        "f1",
        "numpad0",
        "scrolllock",
        "pause",
    ] {
        assert!(!parse_key(name).unwrap().is_extended(), "{name}");
    }
}

#[cfg(windows)]
#[test]
fn builds_keyboard_input_with_virtual_key_scan_code_and_flags() {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC,
        MapVirtualKeyW, VIRTUAL_KEY,
    };

    let down = keyboard_input(parse_key("a").unwrap(), true);
    assert_eq!(down.r#type, INPUT_KEYBOARD);
    // SAFETY: INPUT_KEYBOARD guarantees that the union holds a KEYBDINPUT.
    let ki = unsafe { down.Anonymous.ki };
    assert_eq!(ki.wVk, VIRTUAL_KEY(0x41));
    assert_eq!(ki.dwFlags, KEYBD_EVENT_FLAGS(0));
    assert_ne!(ki.wScan, 0);
    // SAFETY: MapVirtualKeyW has no pointer arguments and no preconditions.
    let expected_scan = unsafe { MapVirtualKeyW(0x41, MAPVK_VK_TO_VSC) as u16 };
    assert_eq!(ki.wScan, expected_scan);

    let up = keyboard_input(parse_key("left").unwrap(), false);
    // SAFETY: INPUT_KEYBOARD guarantees that the union holds a KEYBDINPUT.
    let ki = unsafe { up.Anonymous.ki };
    assert_eq!(ki.wVk, VIRTUAL_KEY(0x25));
    assert!(ki.dwFlags.contains(KEYEVENTF_EXTENDEDKEY));
    assert!(ki.dwFlags.contains(KEYEVENTF_KEYUP));
    assert_ne!(ki.wScan, 0);
}
