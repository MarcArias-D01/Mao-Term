//! Spawning the background `ssh` without side effects on the desktop.

use std::process::Command;

/// Windows: no console window flashes up for the background `ssh.exe`.
#[cfg(windows)]
pub(crate) fn no_console(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
pub(crate) fn no_console(_cmd: &mut Command) {}
