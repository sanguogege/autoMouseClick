use super::*;
use crate::test_support::TempDir;

fn at(line: usize, step: Step) -> Node {
    Node::new(step, line)
}

#[test]
fn parses_the_whole_command_set_and_nested_repeats() {
    let source = concat!(
        "\u{feff}# a comment on its own line\r\n",
        "move -10 20   # trailing comments are allowed\r\n",
        "left_click\r\n",
        "right_click\r\n",
        "delay 150\r\n",
        "scroll_up 2\r\n",
        "scroll_down 3\r\n",
        "left_down\r\n",
        "left_up\r\n",
        "right_down\r\n",
        "right_up\r\n",
        "REPEAT 2\r\n",
        "  left_click\r\n",
        "  repeat 3\r\n",
        "    delay 5\r\n",
        "  end\r\n",
        "end\r\n",
    );

    let script = Script::parse(source).expect("script should parse");
    assert_eq!(
        script.steps(),
        &[
            at(2, Step::MoveTo { x: -10, y: 20 }),
            at(3, Step::Click(MouseButton::Left)),
            at(4, Step::Click(MouseButton::Right)),
            at(5, Step::Delay(Duration::from_millis(150))),
            at(
                6,
                Step::Scroll {
                    up: true,
                    notches: 2,
                },
            ),
            at(
                7,
                Step::Scroll {
                    up: false,
                    notches: 3,
                },
            ),
            at(8, Step::Press(MouseButton::Left)),
            at(9, Step::Release(MouseButton::Left)),
            at(10, Step::Press(MouseButton::Right)),
            at(11, Step::Release(MouseButton::Right)),
            at(
                12,
                Step::Repeat {
                    times: 2,
                    body: vec![
                        at(13, Step::Click(MouseButton::Left)),
                        at(
                            14,
                            Step::Repeat {
                                times: 3,
                                body: vec![at(15, Step::Delay(Duration::from_millis(5)))],
                            },
                        ),
                    ],
                },
            ),
        ]
    );
}

#[test]
fn blank_and_comment_only_scripts_are_rejected() {
    let _language = crate::test_support::english();
    assert_eq!(
        Script::parse(" \n# only a comment\n\r\n").unwrap_err(),
        "the script has no commands"
    );
    assert_eq!(Script::parse("").unwrap_err(), "the script has no commands");
}

#[test]
fn errors_name_the_offending_line() {
    let _language = crate::test_support::english();
    assert_eq!(
        Script::parse("left_click\njump 5").unwrap_err(),
        "line 2: unknown command \"jump\" (expected delay, move, left_click, right_click, \
             left_down, left_up, right_down, right_up, key_down, key_up, key_press, \
             scroll_up, scroll_down, repeat or end)"
    );
    assert_eq!(
        Script::parse("delay nope").unwrap_err(),
        "line 1: invalid delay \"nope\""
    );
    assert_eq!(
        Script::parse("move 10").unwrap_err(),
        "line 1: move expects 2 arguments, got 1"
    );
    assert_eq!(
        Script::parse("left_click now").unwrap_err(),
        "line 1: left_click expects 0 arguments, got 1"
    );
    assert_eq!(
        Script::parse("scroll_up 0").unwrap_err(),
        "line 1: scroll_up needs at least one wheel notch"
    );
    assert_eq!(
        Script::parse("scroll_down 999999999").unwrap_err(),
        "line 1: scroll amount is too large"
    );
}

#[test]
fn repeat_blocks_must_be_well_formed() {
    let _language = crate::test_support::english();
    assert_eq!(
        Script::parse("repeat 2\nleft_click").unwrap_err(),
        "line 1: repeat is missing its matching end"
    );
    assert_eq!(
        Script::parse("left_click\nend").unwrap_err(),
        "line 2: end has no matching repeat"
    );
    assert_eq!(
        Script::parse("repeat 2\nend").unwrap_err(),
        "line 1: repeat has an empty body; put at least one command before end"
    );
    assert_eq!(
        Script::parse("repeat 0\nleft_click\nend").unwrap_err(),
        "line 1: repeat count must be at least 1"
    );
    assert_eq!(
        Script::parse("repeat 1000001\nleft_click\nend").unwrap_err(),
        "line 1: repeat count must not exceed 1000000"
    );
}

#[test]
fn nesting_depth_is_limited() {
    let _language = crate::test_support::english();
    let mut source = String::new();
    for _ in 0..=MAX_REPEAT_DEPTH {
        source.push_str("repeat 1\n");
    }
    source.push_str("left_click\n");
    for _ in 0..=MAX_REPEAT_DEPTH {
        source.push_str("end\n");
    }

    assert_eq!(
        Script::parse(&source).unwrap_err(),
        format!(
            "line {}: repeat blocks are nested too deeply (maximum {MAX_REPEAT_DEPTH})",
            MAX_REPEAT_DEPTH + 1
        )
    );
}

#[test]
fn command_names_are_case_insensitive() {
    let script = Script::parse("LEFT_CLICK\nDelay 20\nScroll_Up 1").unwrap();
    assert_eq!(
        script.steps(),
        &[
            at(1, Step::Click(MouseButton::Left)),
            at(2, Step::Delay(Duration::from_millis(20))),
            at(
                3,
                Step::Scroll {
                    up: true,
                    notches: 1,
                },
            ),
        ]
    );
}

#[test]
fn button_state_errors_are_rejected_before_execution() {
    let _language = crate::test_support::english();
    for (source, expected) in [
        (
            "left_down\nleft_down",
            "line 2: left_down cannot run while the left button is already held.",
        ),
        (
            "left_down\nleft_click",
            "line 2: left_click cannot run while the left button is held. Release it with left_up first.",
        ),
        ("left_up", "line 1: left_up has no matching left_down."),
        (
            "left_down\nright_down",
            "line 1: The script ended with a mouse button still held. Add the matching left_up or right_up.",
        ),
        (
            "repeat 1000000\n  left_down\nend",
            "line 2: left_down cannot run while the left button is already held.",
        ),
        (
            "repeat 5\n  left_down\n  left_up\nend\nleft_up",
            "line 5: left_up has no matching left_down.",
        ),
        (
            "repeat 2\n  left_down\n  left_click\nend",
            "line 3: left_click cannot run while the left button is held. Release it with left_up first.",
        ),
        (
            "left_down\nright_down\nright_up",
            "line 1: The script ended with a mouse button still held. Add the matching left_up or right_up.",
        ),
    ] {
        let script = Script::parse(source).expect("syntax should still parse");
        assert_eq!(
            script.validate_input_state().unwrap_err(),
            expected,
            "{source}"
        );
    }
}

#[test]
fn button_state_validation_accepts_matched_and_nested_repeats() {
    let _language = crate::test_support::english();
    for source in [
        "left_down\nleft_up",
        "left_down\nright_down\nright_up\nleft_up",
        "repeat 1000000\n  delay 0\nend",
        "repeat 3\n  left_down\n  repeat 2\n    right_down\n    right_up\n  end\n  left_up\nend",
        "repeat 5\n  right_click\nend\nright_down\nright_up",
    ] {
        let script = Script::parse(source).expect("syntax should parse");
        assert!(script.validate_input_state().is_ok(), "{source}");
    }
}

#[test]
fn parses_keyboard_commands_and_key_names() {
    let source = concat!(
        "key_down Ctrl\n",
        "key_press c\n",
        "key_up CTRL\n",
        "key_press F12\n",
        "key_down ralt\n",
        "key_up ralt\n",
        "key_press semicolon\n",
        "key_press numpad5\n",
    );
    let script = Script::parse(source).expect("keyboard script should parse");
    assert_eq!(
        script.steps(),
        &[
            at(1, Step::KeyDown(parse_key("ctrl").unwrap())),
            at(2, Step::KeyPress(parse_key("c").unwrap())),
            at(3, Step::KeyUp(parse_key("ctrl").unwrap())),
            at(4, Step::KeyPress(parse_key("f12").unwrap())),
            at(5, Step::KeyDown(parse_key("ralt").unwrap())),
            at(6, Step::KeyUp(parse_key("ralt").unwrap())),
            at(7, Step::KeyPress(parse_key("semicolon").unwrap())),
            at(8, Step::KeyPress(parse_key("numpad5").unwrap())),
        ]
    );
    assert!(script.validate_input_state().is_ok());
}

#[test]
fn keyboard_command_errors_name_the_offending_line() {
    let _language = crate::test_support::english();
    assert_eq!(
        Script::parse("key_press notakey").unwrap_err(),
        "line 1: unknown key \"notakey\" (expected a-z, 0-9, f1-f24, a modifier, navigation, numpad, lock, system or punctuation key; see README for all names)"
    );
    assert_eq!(
        Script::parse("key_down").unwrap_err(),
        "line 1: key_down expects 1 argument, got 0"
    );
    assert_eq!(
        Script::parse("key_press a b").unwrap_err(),
        "line 1: key_press expects 1 argument, got 2"
    );
}

#[test]
fn keyboard_state_errors_are_rejected_before_execution() {
    let _language = crate::test_support::english();
    for (source, expected) in [
        (
            "key_down ctrl\nkey_down ctrl",
            "line 2: key_down cannot run while the key ctrl is already held.",
        ),
        (
            "key_down ctrl\nkey_down lctrl",
            "line 2: key_down cannot run while the key ctrl is already held.",
        ),
        (
            "key_down shift\nkey_down lshift",
            "line 2: key_down cannot run while the key shift is already held.",
        ),
        (
            "key_down ctrl\nkey_press ctrl",
            "line 2: key_press cannot run while the key ctrl is already held. Release it with key_up first.",
        ),
        (
            "key_up ctrl",
            "line 1: key_up has no matching key_down for the key ctrl.",
        ),
        (
            "key_down ctrl",
            "line 1: The script ended with keys still held (ctrl). Add the matching key_up commands.",
        ),
        (
            "repeat 1000000\n  key_down a\nend",
            "line 2: key_down cannot run while the key a is already held.",
        ),
        (
            "key_down ctrl\nkey_down shift",
            "line 1: The script ended with keys still held (ctrl, shift). Add the matching key_up commands.",
        ),
        (
            "left_down\nkey_down ctrl",
            "line 1: The script ended with a mouse button and keys still held (ctrl). Add the matching left_up/right_up and key_up commands.",
        ),
    ] {
        let script = Script::parse(source).expect("syntax should still parse");
        assert_eq!(
            script.validate_input_state().unwrap_err(),
            expected,
            "{source}"
        );
    }
}

#[test]
fn keyboard_state_validation_accepts_matched_and_nested_repeats() {
    for source in [
        "key_down ctrl\nkey_press c\nkey_up ctrl",
        "key_down ctrl\nkey_up lctrl",
        "key_down ctrl\nkey_down rctrl\nkey_up rctrl\nkey_up ctrl",
        "key_down shift\nkey_down ctrl\nkey_press a\nkey_up ctrl\nkey_up shift",
        "repeat 1000000\n  key_down a\n  key_up a\nend",
        "repeat 3\n  key_down ctrl\n  repeat 2\n    key_press c\n  end\n  key_up ctrl\nend",
    ] {
        let script = Script::parse(source).expect("syntax should parse");
        assert!(script.validate_input_state().is_ok(), "{source}");
    }
}

#[test]
fn bundled_example_script_parses() {
    let script = Script::parse(include_str!("../scripts/example.msck"))
        .expect("the bundled example script should parse");
    assert!(script.validate_input_state().is_ok());
}

#[test]
fn load_reports_missing_files_in_readable_language() {
    let _language = crate::test_support::english();
    let dir = TempDir::new("script-missing");
    let path = dir.join("does-not-exist.msck");
    let error = Script::load(path.to_str().unwrap()).unwrap_err();
    assert!(error.starts_with("Could not open script"), "{error}");
}

#[test]
fn load_reads_utf8_files_and_prefixes_parse_errors_with_the_path() {
    let _language = crate::test_support::english();
    let dir = TempDir::new("script-load");
    let valid = dir.join("valid.msck");
    fs::write(&valid, "left_click\n").unwrap();
    let parsed = Script::load(valid.to_str().unwrap()).unwrap();
    assert_eq!(parsed.steps(), &[at(1, Step::Click(MouseButton::Left))]);

    let invalid = dir.join("invalid.msck");
    fs::write(&invalid, "left_click\nfly away\n").unwrap();
    let error = Script::load(invalid.to_str().unwrap()).unwrap_err();
    assert!(error.starts_with("Script \""), "{error}");
    assert!(error.contains("line 2: unknown command"), "{error}");
}
