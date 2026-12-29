//! Parser and in-memory model for MouseClickTool's `.msck` scripts.
//!
//! A script is a UTF-8 text file with one command per line. Timing is part of the script
//! (`delay` and `repeat`), so a custom script does not use the interval, count or random
//! jitter controls from the main window. The parser is deliberately separate from the worker:
//! a script is read and fully validated before a job starts, and the worker only executes the
//! parsed [`Step`] tree.

use std::collections::BTreeMap;
use std::fs;
use std::time::Duration;

use cpui::t;

use crate::keyboard_input::{Key, parse_key};
use crate::mouse_input::{MouseButton, WHEEL_DELTA};

/// Refuse to load a script larger than this. A script is a short list of commands, not a data
/// file, and the limit keeps a mistaken selection (or a huge text file) from stalling the UI
/// while it is read.
pub const MAX_SCRIPT_BYTES: u64 = 1024 * 1024;

/// Maximum number of commands and `repeat` blocks in one script. This prevents a pathological
/// file from consuming an unbounded amount of memory before the job even starts.
const MAX_STEPS: usize = 10_000;
const MAX_REPEAT_DEPTH: usize = 16;
const MAX_REPEAT_TIMES: u32 = 1_000_000;

/// One executable command. `Repeat` owns its body, so the parser turns the flat text into a
/// tree and the worker never needs to understand source lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Delay(Duration),
    MoveTo { x: i32, y: i32 },
    Click(MouseButton),
    Press(MouseButton),
    Release(MouseButton),
    KeyPress(Key),
    KeyDown(Key),
    KeyUp(Key),
    Scroll { up: bool, notches: u32 },
    Repeat { times: u32, body: Vec<Node> },
}

/// One executable step with its 1-based source line, so validation can name the exact command
/// that broke an input-state rule without keeping a second parallel tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    pub step: Step,
    pub line: usize,
}

impl Node {
    pub const fn new(step: Step, line: usize) -> Self {
        Self { step, line }
    }
}

/// A parsed script. The parser guarantees at least one top-level step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Script {
    steps: Vec<Node>,
}

impl Script {
    /// Parses `.msck` source. Errors include the 1-based source line whenever they can.
    pub fn parse(source: &str) -> Result<Self, String> {
        // A BOM is common in files saved by Windows editors and is not part of the first command.
        let source = source.strip_prefix('\u{feff}').unwrap_or(source);
        let mut root = Vec::new();
        let mut open_repeats: Vec<Frame> = Vec::new();
        let mut node_count = 0usize;

        for (index, raw_line) in source.lines().enumerate() {
            let line_number = index + 1;
            let line = raw_line
                .split_once('#')
                .map_or(raw_line, |(before, _)| before)
                .trim();
            if line.is_empty() {
                continue;
            }

            let mut tokens = line.split_whitespace();
            let command = tokens.next().expect("trimmed line is not empty");
            let supplied = tokens.clone().count();
            if command.eq_ignore_ascii_case("repeat") {
                expect_token_count(command, line_number, supplied, 1)?;
                let times = parse_number::<u32>(
                    tokens.next().expect("arity checked"),
                    line_number,
                    "script-what-repeat-count",
                )?;
                if times == 0 {
                    return Err(line_error(
                        line_number,
                        t!("script-repeat-too-small").to_string(),
                    ));
                }
                if times > MAX_REPEAT_TIMES {
                    return Err(line_error(
                        line_number,
                        t!("script-repeat-too-large", max = MAX_REPEAT_TIMES).to_string(),
                    ));
                }
                if open_repeats.len() >= MAX_REPEAT_DEPTH {
                    return Err(line_error(
                        line_number,
                        t!("script-repeat-too-deep", depth = MAX_REPEAT_DEPTH).to_string(),
                    ));
                }
                open_repeats.push(Frame {
                    times,
                    line: line_number,
                    steps: Vec::new(),
                });
                continue;
            }

            if command.eq_ignore_ascii_case("end") {
                expect_token_count(command, line_number, supplied, 0)?;
                let Some(frame) = open_repeats.pop() else {
                    return Err(line_error(
                        line_number,
                        t!("script-end-no-repeat").to_string(),
                    ));
                };
                if frame.steps.is_empty() {
                    return Err(line_error(
                        frame.line,
                        t!("script-repeat-empty").to_string(),
                    ));
                }
                add_step(
                    &mut root,
                    &mut open_repeats,
                    Node::new(
                        Step::Repeat {
                            times: frame.times,
                            body: frame.steps,
                        },
                        frame.line,
                    ),
                    &mut node_count,
                    line_number,
                )?;
                continue;
            }

            let step = parse_command(command, tokens, supplied, line_number)?;
            add_step(
                &mut root,
                &mut open_repeats,
                Node::new(step, line_number),
                &mut node_count,
                line_number,
            )?;
        }

        if let Some(frame) = open_repeats.last() {
            return Err(line_error(
                frame.line,
                t!("script-repeat-missing-end").to_string(),
            ));
        }
        if root.is_empty() {
            return Err(t!("script-no-commands").to_string());
        }
        Ok(Self { steps: root })
    }

    /// Reads and parses a script file. The returned message is suitable for the UI toast.
    pub fn load(path: &str) -> Result<Self, String> {
        let metadata = fs::metadata(path).map_err(|error| {
            t!(
                "script-open-failed",
                path = path,
                detail = error.to_string()
            )
            .to_string()
        })?;
        if !metadata.is_file() {
            return Err(t!("script-not-a-file", path = path).to_string());
        }
        if metadata.len() > MAX_SCRIPT_BYTES {
            return Err(t!(
                "script-too-large",
                path = path,
                bytes = metadata.len(),
                max = MAX_SCRIPT_BYTES
            )
            .to_string());
        }
        let source = fs::read_to_string(path).map_err(|error| {
            t!(
                "script-read-failed",
                path = path,
                detail = error.to_string()
            )
            .to_string()
        })?;
        Self::parse(&source)
            .map_err(|error| t!("script-with-path", path = path, error = error).to_string())
    }

    pub fn steps(&self) -> &[Node] {
        &self.steps
    }

    /// Checks mouse and keyboard down/up state through every command, including repeated
    /// iterations, so a state error is reported before any input is injected. A repeat is
    /// deterministic over the held-input state, so once a state repeats, all later iterations
    /// follow the same safe cycle.
    pub fn validate_input_state(&self) -> Result<(), String> {
        let mut tracker = InputTracker::default();
        validate_steps(&self.steps, &mut tracker)?;
        let button_line = tracker.pressed_buttons_at.into_iter().flatten().min();
        let key_line = tracker
            .keys
            .held()
            .filter_map(|key| tracker.pressed_keys_at.get(&key).copied())
            .min();
        let buttons = tracker.buttons.any();
        let keys = tracker.keys.any();
        let key_names = tracker.keys.key_names();
        match (buttons, keys) {
            (false, false) => Ok(()),
            (true, false) => Err(line_error(
                button_line.unwrap_or(1),
                t!("error-script-ends-held").to_string(),
            )),
            (false, true) => Err(line_error(
                key_line.unwrap_or(1),
                t!("error-script-ends-held-key", keys = key_names).to_string(),
            )),
            (true, true) => {
                // Point at the earliest press that was never released.
                let line = button_line.into_iter().chain(key_line).min().unwrap_or(1);
                Err(line_error(
                    line,
                    t!("error-script-ends-held-both", keys = key_names).to_string(),
                ))
            }
        }
    }
}

/// The logical state of the two mouse buttons. Both the script pre-check and the live
/// `HeldButtons` driver use these transitions, so their rules and error messages cannot drift
/// apart. The methods only describe the state; the caller performs the real OS input and keeps
/// this value only once that input succeeded.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct ButtonState(u8);

impl ButtonState {
    const LEFT: u8 = 1;
    const RIGHT: u8 = 2;

    const fn bit(button: MouseButton) -> u8 {
        match button {
            MouseButton::Left => Self::LEFT,
            MouseButton::Right => Self::RIGHT,
        }
    }

    pub(crate) const fn is_held(self, button: MouseButton) -> bool {
        self.0 & Self::bit(button) != 0
    }

    fn set(&mut self, button: MouseButton, held: bool) {
        if held {
            self.0 |= Self::bit(button);
        } else {
            self.0 &= !Self::bit(button);
        }
    }

    pub(crate) const fn any(self) -> bool {
        self.0 != 0
    }

    pub(crate) fn after_press(mut self, button: MouseButton) -> Result<Self, String> {
        if self.is_held(button) {
            let down = format!("{}_down", button_name(button));
            let word = button_word(button);
            return Err(t!("error-press-already-held", down = down, button = word).to_string());
        }
        self.set(button, true);
        Ok(self)
    }

    pub(crate) fn after_release(mut self, button: MouseButton) -> Result<Self, String> {
        if !self.is_held(button) {
            let name = button_name(button);
            let up = format!("{name}_up");
            let down = format!("{name}_down");
            return Err(t!("error-release-without-press", up = up, down = down).to_string());
        }
        self.set(button, false);
        Ok(self)
    }

    pub(crate) fn check_click(self, button: MouseButton) -> Result<(), String> {
        if self.is_held(button) {
            let name = button_name(button);
            let click = format!("{name}_click");
            let up = format!("{name}_up");
            let word = button_word(button);
            return Err(t!(
                "error-click-while-held",
                click = click,
                button = word,
                up = up
            )
            .to_string());
        }
        Ok(())
    }
}

/// The logical state of the keys held by a script. It follows the same transition rules as
/// [`ButtonState`] so pre-validation and the live `HeldKeys` driver cannot drift apart.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct KeyState {
    /// Keys in press order, so cleanup releases the most recently pressed key first and
    /// messages list keys in the order they were pressed.
    held: Vec<Key>,
}

impl KeyState {
    pub(crate) fn is_held(&self, key: Key) -> bool {
        self.held.contains(&key)
    }

    pub(crate) fn any(&self) -> bool {
        !self.held.is_empty()
    }

    pub(crate) fn held(&self) -> impl Iterator<Item = Key> + '_ {
        self.held.iter().copied()
    }

    pub(crate) fn key_names(&self) -> String {
        self.held
            .iter()
            .map(|key| key.name())
            .collect::<Vec<_>>()
            .join(", ")
    }

    pub(crate) fn after_press(mut self, key: Key) -> Result<Self, String> {
        if self.is_held(key) {
            return Err(t!(
                "error-key-press-already-held",
                down = "key_down",
                key = key.name()
            )
            .to_string());
        }
        self.held.push(key);
        Ok(self)
    }

    pub(crate) fn after_release(mut self, key: Key) -> Result<Self, String> {
        let Some(index) = self.held.iter().position(|held| *held == key) else {
            return Err(t!(
                "error-key-release-without-press",
                up = "key_up",
                down = "key_down",
                key = key.name()
            )
            .to_string());
        };
        self.held.remove(index);
        Ok(self)
    }

    pub(crate) fn check_tap(&self, key: Key) -> Result<(), String> {
        if self.is_held(key) {
            return Err(t!(
                "error-key-tap-while-held",
                press = "key_press",
                key = key.name(),
                up = "key_up"
            )
            .to_string());
        }
        Ok(())
    }
}

const fn button_index(button: MouseButton) -> usize {
    match button {
        MouseButton::Left => 0,
        MouseButton::Right => 1,
    }
}

#[derive(Default)]
struct InputTracker {
    buttons: ButtonState,
    keys: KeyState,
    pressed_buttons_at: [Option<usize>; 2],
    pressed_keys_at: BTreeMap<Key, usize>,
}

fn validate_steps(steps: &[Node], tracker: &mut InputTracker) -> Result<(), String> {
    for node in steps {
        let line = node.line;
        match &node.step {
            Step::Delay(_) | Step::MoveTo { .. } | Step::Scroll { .. } => {}
            Step::Click(button) => {
                tracker
                    .buttons
                    .check_click(*button)
                    .map_err(|error| line_error(line, error))?;
            }
            Step::Press(button) => {
                tracker.buttons = tracker
                    .buttons
                    .after_press(*button)
                    .map_err(|error| line_error(line, error))?;
                tracker.pressed_buttons_at[button_index(*button)] = Some(line);
            }
            Step::Release(button) => {
                tracker.buttons = tracker
                    .buttons
                    .after_release(*button)
                    .map_err(|error| line_error(line, error))?;
                tracker.pressed_buttons_at[button_index(*button)] = None;
            }
            Step::KeyPress(key) => {
                tracker
                    .keys
                    .check_tap(*key)
                    .map_err(|error| line_error(line, error))?;
            }
            Step::KeyDown(key) => {
                tracker.keys = tracker
                    .keys
                    .clone()
                    .after_press(*key)
                    .map_err(|error| line_error(line, error))?;
                tracker.pressed_keys_at.insert(*key, line);
            }
            Step::KeyUp(key) => {
                tracker.keys = tracker
                    .keys
                    .clone()
                    .after_release(*key)
                    .map_err(|error| line_error(line, error))?;
                tracker.pressed_keys_at.remove(key);
            }
            Step::Repeat { times, body } => {
                // Each iteration is deterministic over the held-input state. Once a state
                // repeats, skip whole cycles, then simulate the remainder so the state left for
                // the commands after this repeat is exact.
                let mut seen = BTreeMap::new();
                let mut iteration = 0u32;
                while iteration < *times {
                    let snapshot = (tracker.buttons, tracker.keys.clone());
                    if let Some(first) = seen.get(&snapshot).copied() {
                        let cycle = iteration - first;
                        let remaining = (*times - iteration) % cycle;
                        for _ in 0..remaining {
                            validate_steps(body, tracker)?;
                        }
                        break;
                    }
                    seen.insert(snapshot, iteration);
                    validate_steps(body, tracker)?;
                    iteration += 1;
                }
            }
        }
    }
    Ok(())
}

fn button_name(button: MouseButton) -> &'static str {
    match button {
        MouseButton::Left => "left",
        MouseButton::Right => "right",
    }
}

fn button_word(button: MouseButton) -> String {
    match button {
        MouseButton::Left => t!("button-left").to_string(),
        MouseButton::Right => t!("button-right").to_string(),
    }
}

struct Frame {
    times: u32,
    /// Line of the `repeat` command, used when this block is left unclosed.
    line: usize,
    steps: Vec<Node>,
}

fn parse_command(
    command_token: &str,
    mut args: std::str::SplitWhitespace<'_>,
    supplied: usize,
    line_number: usize,
) -> Result<Step, String> {
    let command = command_token.to_ascii_lowercase();
    match command.as_str() {
        "delay" => {
            expect_token_count(command_token, line_number, supplied, 1)?;
            let millis = parse_number::<u64>(
                args.next().expect("arity checked"),
                line_number,
                "script-what-delay",
            )?;
            Ok(Step::Delay(Duration::from_millis(millis)))
        }
        "move" => {
            expect_token_count(command_token, line_number, supplied, 2)?;
            let x = parse_number::<i32>(
                args.next().expect("arity checked"),
                line_number,
                "script-what-x",
            )?;
            let y = parse_number::<i32>(
                args.next().expect("arity checked"),
                line_number,
                "script-what-y",
            )?;
            Ok(Step::MoveTo { x, y })
        }
        "left_click" => no_arg(
            command_token,
            line_number,
            supplied,
            Step::Click(MouseButton::Left),
        ),
        "right_click" => no_arg(
            command_token,
            line_number,
            supplied,
            Step::Click(MouseButton::Right),
        ),
        "left_down" => no_arg(
            command_token,
            line_number,
            supplied,
            Step::Press(MouseButton::Left),
        ),
        "left_up" => no_arg(
            command_token,
            line_number,
            supplied,
            Step::Release(MouseButton::Left),
        ),
        "right_down" => no_arg(
            command_token,
            line_number,
            supplied,
            Step::Press(MouseButton::Right),
        ),
        "right_up" => no_arg(
            command_token,
            line_number,
            supplied,
            Step::Release(MouseButton::Right),
        ),
        "key_down" | "key_up" | "key_press" => {
            expect_token_count(command_token, line_number, supplied, 1)?;
            let token = args.next().expect("arity checked");
            let key = parse_key(token).ok_or_else(|| {
                line_error(
                    line_number,
                    t!("script-unknown-key", key = token).to_string(),
                )
            })?;
            Ok(match command.as_str() {
                "key_down" => Step::KeyDown(key),
                "key_up" => Step::KeyUp(key),
                "key_press" => Step::KeyPress(key),
                _ => unreachable!("matched key command"),
            })
        }
        "scroll_up" | "scroll_down" => {
            expect_token_count(command_token, line_number, supplied, 1)?;
            let notches = parse_number::<u32>(
                args.next().expect("arity checked"),
                line_number,
                "script-what-scroll-amount",
            )?;
            if notches == 0 {
                return Err(line_error(
                    line_number,
                    t!("script-scroll-needs-notch", command = command).to_string(),
                ));
            }
            // The run loop multiplies notches by WHEEL_DELTA in an i32. Reject an amount that
            // could overflow it here, where the error can still point at the offending line.
            if notches > (i32::MAX / WHEEL_DELTA) as u32 {
                return Err(line_error(
                    line_number,
                    t!("script-scroll-too-large").to_string(),
                ));
            }
            Ok(Step::Scroll {
                up: command == "scroll_up",
                notches,
            })
        }
        _ => Err(line_error(
            line_number,
            t!("script-unknown-command", command = command_token).to_string(),
        )),
    }
}

fn add_step(
    root: &mut Vec<Node>,
    open_repeats: &mut [Frame],
    node: Node,
    node_count: &mut usize,
    line_number: usize,
) -> Result<(), String> {
    *node_count += 1;
    if *node_count > MAX_STEPS {
        return Err(line_error(
            line_number,
            t!("script-too-many-steps", max = MAX_STEPS).to_string(),
        ));
    }
    if let Some(frame) = open_repeats.last_mut() {
        frame.steps.push(node);
    } else {
        root.push(node);
    }
    Ok(())
}

fn no_arg(command: &str, line_number: usize, supplied: usize, step: Step) -> Result<Step, String> {
    expect_token_count(command, line_number, supplied, 0)?;
    Ok(step)
}

fn expect_token_count(
    command: &str,
    line_number: usize,
    supplied: usize,
    wanted: usize,
) -> Result<(), String> {
    if supplied == wanted {
        return Ok(());
    }
    Err(line_error(
        line_number,
        t!(
            "script-expects-args",
            command = command,
            wanted = wanted,
            supplied = supplied
        )
        .to_string(),
    ))
}

fn parse_number<T: std::str::FromStr>(
    token: &str,
    line_number: usize,
    what_key: &str,
) -> Result<T, String> {
    token.parse::<T>().map_err(|_| {
        let what = t!(what_key).to_string();
        line_error(
            line_number,
            t!("script-invalid-number", what = what, token = token).to_string(),
        )
    })
}

fn line_error(line_number: usize, message: impl std::fmt::Display) -> String {
    let message = message.to_string();
    t!("script-line-error", line = line_number, message = message).to_string()
}
#[cfg(test)]
#[path = "script_tests.rs"]
mod tests;
