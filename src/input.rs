//! Shared Windows `SendInput` wrapper used by the mouse and keyboard modules.

#[cfg(windows)]
pub(crate) fn send(
    inputs: &[windows::Win32::UI::Input::KeyboardAndMouse::INPUT],
) -> Result<(), String> {
    use cpui::t;
    use windows::Win32::Foundation::{ERROR_SUCCESS, SetLastError};
    use windows::Win32::UI::Input::KeyboardAndMouse::SendInput;

    let expected = inputs.len();
    // SendInput is not guaranteed to update the last-error value when it injects nothing, so
    // clear any error left by an earlier call on this thread before asking it to send.
    // SAFETY: SetLastError has no preconditions.
    unsafe {
        SetLastError(ERROR_SUCCESS);
    }
    // SAFETY: `inputs` is a valid slice of initialized INPUT values for the duration of the call.
    let sent = unsafe {
        SendInput(
            inputs,
            std::mem::size_of::<windows::Win32::UI::Input::KeyboardAndMouse::INPUT>() as i32,
        )
    };
    if sent as usize == expected {
        Ok(())
    } else {
        // SendInput does not promise to set the last error when it injects nothing (for example
        // when the foreground window is elevated and UIPI blocks the input), so a zero error code
        // must not be shown as "The operation completed successfully."
        let error = std::io::Error::last_os_error();
        let detail = if error.raw_os_error() == Some(0) {
            t!("error-send-input-no-detail").to_string()
        } else {
            error.to_string()
        };
        Err(t!(
            "error-send-input",
            sent = sent,
            expected = expected,
            detail = detail
        )
        .to_string())
    }
}
