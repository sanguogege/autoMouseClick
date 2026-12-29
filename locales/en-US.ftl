app-title = autoMouseClick

interval = Interval-ms
hotkey = Hotkey
click-count = Click count
hold-behavior = Behavior
hold-until-stopped = Holds the button until you press Stop
script-file = Script file
random-jitter = Random jitter
start = Start ({ $hotkey })
stop = Stop ({ $hotkey })
start-without-hotkey = Start
stop-without-hotkey = Stop
hotkey-custom = Custom
hotkey-recording-button = Press keys…
hotkey-recording = Press Ctrl or Alt (optionally with Shift) + a key (Esc cancels)
hotkey-needs-modifier = Must include Ctrl or Alt (Esc cancels)
hotkey-unsupported = Key not supported; try another combination
hotkey-unavailable = Hotkey { $hotkey } is not registered; change it or press { $action } to retry
job-finished = { $count ->
    [one] Task finished: { $count } action completed.
   *[other] Task finished: { $count } actions completed.
}
job-stopped = { $count ->
    [one] Task stopped after { $count } action.
   *[other] Task stopped after { $count } actions.
}
job-finished-steps = { $count ->
    [one] Custom script finished after { $count } step.
   *[other] Custom script finished after { $count } steps.
}
job-stopped-steps = { $count ->
    [one] Custom script stopped after { $count } step.
   *[other] Custom script stopped after { $count } steps.
}
job-finished-hold = Long press finished; the mouse button was released.
job-stopped-hold = Long press stopped; the mouse button was released.
job-stopped-hold-before-start = Long press stopped before the mouse button was pressed.

mode-left-click = Left click
mode-right-click = Right click
mode-left-hold = Left long press
mode-right-hold = Right long press
mode-scroll-up = Scroll up
mode-scroll-down = Scroll down
mode-custom = Custom script
script-timing-hint = Timing is set by delay / repeat

choose-script-title = Choose a script file
choose-script = Choose a script file…
mouseclicktool-scripts = autoMouseClick scripts
all-files = All files

switch-language = Switch to Chinese
minimize = Minimize
close = Close

# Errors shown in the UI or in script parse messages.
button-left = left
button-right = right
error-script-file-first = Choose a script file first.
error-interval-positive = Interval must be greater than zero.
error-count-positive = Click count must be greater than zero.
error-script-not-loaded = The custom script has not been loaded.
error-job-running = A click job is already running.
error-start-click-thread = Could not start the click thread: { $detail }
error-worker-stopped = The click thread stopped unexpectedly.
error-release-button = Could not release the mouse button: { $detail }
error-release-held-button = Could not release a held mouse button: { $detail }
error-release-held-after-stop = Could not release a held mouse button after Stop: { $detail }
error-release-held-key = Could not release a held key: { $detail }
error-release-held-key-after-stop = Could not release a held key after Stop: { $detail }
error-release-held-both = Could not release a held mouse button or key: { $button } / { $key }
error-release-held-both-after-stop = Could not release a held mouse button or key after Stop: { $button } / { $key }
error-release-held-also = { $error } Also, a held mouse button could not be released: { $release_error }
error-release-held-also-key = { $error } Also, a held key could not be released: { $release_error }
error-release-held-also-both = { $error } Also, a held mouse button could not be released: { $button_error }; a held key could not be released: { $key_error }
error-script-ends-held = The script ended with a mouse button still held. Add the matching left_up or right_up.
error-script-ends-held-key = The script ended with keys still held ({ $keys }). Add the matching key_up commands.
error-script-ends-held-both = The script ended with a mouse button and keys still held ({ $keys }). Add the matching left_up/right_up and key_up commands.
error-click-while-held = { $click } cannot run while the { $button } button is held. Release it with { $up } first.
error-press-already-held = { $down } cannot run while the { $button } button is already held.
error-release-without-press = { $up } has no matching { $down }.
error-key-release-without-press = { $up } has no matching { $down } for the key { $key }.
error-key-press-already-held = { $down } cannot run while the key { $key } is already held.
error-key-tap-while-held = { $press } cannot run while the key { $key } is already held. Release it with { $up } first.
error-scroll-too-large = Scroll amount is too large.
error-mouse-windows-only = Mouse input is currently implemented for Windows only.
error-keyboard-windows-only = Keyboard input is currently implemented for Windows only.
error-move-windows-only = Moving the mouse is currently implemented for Windows only.
error-move-failed = Could not move the pointer to ({ $x }, { $y }): { $detail }
error-send-input = SendInput injected { $sent } of { $expected } events: { $detail }
error-send-input-no-detail = the system gave no error detail; the target window may be running elevated

script-no-commands = the script has no commands
script-open-failed = Could not open script "{ $path }": { $detail }
script-not-a-file = Script path "{ $path }" is not a file.
script-too-large = Script "{ $path }" is too large ({ $bytes } bytes; maximum { $max }).
script-read-failed = Could not read script "{ $path }" as UTF-8 text: { $detail }
script-with-path = Script "{ $path }": { $error }
script-line-error = line { $line }: { $message }
script-repeat-too-small = repeat count must be at least 1
script-repeat-too-large = repeat count must not exceed { $max }
script-repeat-too-deep = repeat blocks are nested too deeply (maximum { $depth })
script-end-no-repeat = end has no matching repeat
script-repeat-empty = repeat has an empty body; put at least one command before end
script-repeat-missing-end = repeat is missing its matching end
script-unknown-command = unknown command "{ $command }" (expected delay, move, left_click, right_click, left_down, left_up, right_down, right_up, key_down, key_up, key_press, scroll_up, scroll_down, repeat or end)
script-unknown-key = unknown key "{ $key }" (expected a-z, 0-9, f1-f24, a modifier, navigation, numpad, lock, system or punctuation key; see README for all names)
script-expects-args = { $wanted ->
    [one] { $command } expects 1 argument, got { $supplied }
   *[other] { $command } expects { $wanted } arguments, got { $supplied }
}
script-invalid-number = invalid { $what } "{ $token }"
script-what-delay = delay
script-what-repeat-count = repeat count
script-what-scroll-amount = scroll amount
script-what-x = x
script-what-y = y
script-scroll-needs-notch = { $command } needs at least one wheel notch
script-scroll-too-large = scroll amount is too large
script-too-many-steps = script has too many commands (maximum { $max } commands and repeat blocks)

error-hotkeys-windows-only = Global hotkeys are currently implemented for Windows only.
error-start-hotkey-thread = Could not start the hotkey thread: { $detail }
error-hotkey-thread-stopped = The hotkey thread stopped before registering its key.
error-hotkey-start-timeout = The hotkey listener did not become ready in time.
error-hotkey-register = Hotkey { $combo } could not be registered: { $detail }
error-hotkey-occupied = Hotkey { $combo } is already in use by another program.
hotkey-error-restored = The previous hotkey { $hotkey } has been restored.
error-start-recorder-thread = Could not start the key recording thread: { $detail }
error-recorder-thread-stopped = The key recording thread stopped before it was ready.
error-recorder-start-timeout = The key recording thread did not become ready in time.
error-recorder-interrupted = Key recording stopped unexpectedly. Please try again.
error-install-key-hook = Could not install the keyboard hook: { $detail }
error-hotkey-listener-stuck = The previous listener for hotkey { $combo } has not exited yet; try again shortly.
