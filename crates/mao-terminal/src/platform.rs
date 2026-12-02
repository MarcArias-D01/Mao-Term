//! OS-specific helpers. See `docs/skills/cross-platform/SKILL.md`.

/// Default shell (program and arguments) when none is configured.
///
/// Windows: `pwsh` (PowerShell 7) if found on `PATH`, else `powershell`.
/// Unix: `$SHELL`, else `/bin/bash`.
#[cfg(windows)]
pub fn default_shell() -> (String, Vec<String>) {
    let program = if find_in_path("pwsh.exe") {
        "pwsh.exe"
    } else {
        "powershell.exe"
    };
    (program.to_owned(), vec!["-NoLogo".to_owned()])
}

#[cfg(not(windows))]
pub fn default_shell() -> (String, Vec<String>) {
    let program = std::env::var("SHELL")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/bin/bash".to_owned());
    (program, Vec::new())
}

/// Handle used to ask a PTY for its line mode.
#[cfg(unix)]
pub type ModeProbe = Option<std::fs::File>;
#[cfg(windows)]
pub struct ModeProbe;

#[cfg(unix)]
pub fn mode_probe(pty: &alacritty_terminal::tty::Pty) -> ModeProbe {
    pty.file().try_clone().ok()
}

#[cfg(windows)]
pub fn mode_probe(_pty: &alacritty_terminal::tty::Pty) -> ModeProbe {
    ModeProbe
}

/// Whether the terminal edits and echoes lines itself (no program reads single
/// keys or hides what is typed). ConPTY can't tell: always `false`.
#[cfg(unix)]
pub fn line_mode(probe: &ModeProbe) -> bool {
    use rustix::termios::{LocalModes, tcgetattr};
    probe
        .as_ref()
        .and_then(|f| tcgetattr(f).ok())
        .is_some_and(|t| {
            t.local_modes
                .contains(LocalModes::ICANON | LocalModes::ECHO)
        })
}

#[cfg(windows)]
pub fn line_mode(_probe: &ModeProbe) -> bool {
    false
}

#[cfg(windows)]
fn find_in_path(exe: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join(exe).is_file()))
}
