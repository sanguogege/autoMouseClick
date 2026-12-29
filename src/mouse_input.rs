//! Thin wrapper around Windows' `SendInput` and `SetCursorPos`.
//!
//! Clicking and scrolling act at the current cursor position. Only an explicit script `move`
//! command changes that position; none of the built-in modes move the pointer.

use cpui::t;

/// One wheel notch. Windows' `mouseData` carries multiples of this value.
pub const WHEEL_DELTA: i32 = 120;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
}

/// Moves the pointer to an absolute position in virtual-screen pixels. Coordinates may be
/// negative when a monitor is placed to the left of or above the primary monitor.
pub fn move_to(x: i32, y: i32) -> Result<(), String> {
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::SetCursorPos;

        // SAFETY: SetCursorPos has no pointer arguments and no other preconditions.
        match unsafe { SetCursorPos(x, y) } {
            Ok(()) => Ok(()),
            Err(error) => Err(t!(
                "error-move-failed",
                x = x,
                y = y,
                detail = error.to_string()
            )
            .to_string()),
        }
    }

    #[cfg(not(windows))]
    {
        let _ = (x, y);
        Err(t!("error-move-windows-only").to_string())
    }
}

/// Holds a mouse button down. The caller must always call [`release`] afterwards.
pub fn press(button: MouseButton) -> Result<(), String> {
    send_button(button, true)
}

/// Releases a button previously held with [`press`].
pub fn release(button: MouseButton) -> Result<(), String> {
    send_button(button, false)
}

fn send_button(button: MouseButton, down: bool) -> Result<(), String> {
    #[cfg(windows)]
    {
        use windows::Win32::UI::Input::KeyboardAndMouse::{
            MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
        };

        let flag = match (button, down) {
            (MouseButton::Left, true) => MOUSEEVENTF_LEFTDOWN,
            (MouseButton::Left, false) => MOUSEEVENTF_LEFTUP,
            (MouseButton::Right, true) => MOUSEEVENTF_RIGHTDOWN,
            (MouseButton::Right, false) => MOUSEEVENTF_RIGHTUP,
        };
        crate::input::send(&[mouse_input(flag, 0)])
    }

    #[cfg(not(windows))]
    {
        let _ = (button, down);
        Err(t!("error-mouse-windows-only").to_string())
    }
}

/// Turns the wheel by `delta`; one notch is `120` (`WHEEL_DELTA`), negative scrolls down.
pub fn wheel(delta: i32) -> Result<(), String> {
    #[cfg(windows)]
    {
        use windows::Win32::UI::Input::KeyboardAndMouse::MOUSEEVENTF_WHEEL;

        crate::input::send(&[mouse_input(MOUSEEVENTF_WHEEL, delta)])
    }

    #[cfg(not(windows))]
    {
        let _ = delta;
        Err(t!("error-mouse-windows-only").to_string())
    }
}

#[cfg(windows)]
fn mouse_input(
    flags: windows::Win32::UI::Input::KeyboardAndMouse::MOUSE_EVENT_FLAGS,
    mouse_data: i32,
) -> windows::Win32::UI::Input::KeyboardAndMouse::INPUT {
    use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_0, INPUT_MOUSE, MOUSEINPUT};

    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: mouse_data as u32,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}
