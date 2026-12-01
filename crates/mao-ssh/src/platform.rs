//! Creating `~/.ssh` and its config with the permissions `ssh` expects.
//! Unix: `ssh` refuses a config others can write, and keys in a folder others
//! can read, so the folder is 0700 and the file 0600. Windows: the files inherit
//! the user profile's ACL, which OpenSSH accepts.

use std::io;
use std::path::Path;

pub(crate) fn create_private_dir(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(dir)
    }
}

/// Creates an empty file; fails if it already exists (never clobbers).
pub(crate) fn create_private_file(path: &Path) -> io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path).map(drop)
}

/// Where Mao-Term's shared SSH connections live (`ControlPath`), one socket
/// per destination (`%C`). Unix only: OpenSSH for Windows can't share them.
#[cfg(unix)]
pub(crate) fn control_path() -> Option<std::path::PathBuf> {
    // The runtime dir is private to the user; the temp dir is the fallback.
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(std::path::PathBuf::from)
        .filter(|d| d.is_dir())
        .unwrap_or_else(std::env::temp_dir);
    Some(base.join("mao-ssh-%C"))
}

#[cfg(not(unix))]
pub(crate) fn control_path() -> Option<std::path::PathBuf> {
    None
}
