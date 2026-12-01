//! SSH hosts for the SSH panel and autocomplete, read from the OpenSSH config
//! (`~/.ssh/config` and the files it `Include`s) and `~/.ssh/known_hosts`.
//! Read-only: Mao-Term never rewrites these files (ADR 0008).
//! See `docs/specs/ssh-manager.md`.

mod command;
mod config;
mod known_hosts;
mod platform;
mod service;

use std::path::{Path, PathBuf};

pub use command::host_of_command;
pub use config::resolve;
pub use service::HostService;

/// Where a host comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    /// A `Host` line of a config file (1-based line number).
    Config { file: PathBuf, line: usize },
    /// Only seen in `known_hosts`.
    KnownHost,
}

/// One connectable host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Host {
    /// What you type after `ssh`.
    pub alias: String,
    /// Resolved `HostName` (`None` = the alias itself).
    pub hostname: Option<String>,
    pub user: Option<String>,
    /// Resolved `Port` (`None` = 22).
    pub port: Option<u16>,
    pub origin: Origin,
}

impl Host {
    /// `user@hostname:port`, leaving out what is not set (port 22 included).
    pub fn target(&self) -> String {
        let mut s = String::new();
        if let Some(user) = &self.user {
            s.push_str(user);
            s.push('@');
        }
        s.push_str(self.hostname.as_deref().unwrap_or(&self.alias));
        if let Some(port) = self.port.filter(|p| *p != 22) {
            s.push(':');
            s.push_str(&port.to_string());
        }
        s
    }
}

/// The user's `~/.ssh` folder (`%USERPROFILE%\.ssh` on Windows).
/// `MAO_SSH_DIR` overrides it (tests: never touch the real one).
pub fn ssh_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("MAO_SSH_DIR").filter(|d| !d.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    directories::BaseDirs::new().map(|d| d.home_dir().join(".ssh"))
}

/// Path of the user's OpenSSH config file.
pub fn config_path() -> Option<PathBuf> {
    ssh_dir().map(|d| d.join("config"))
}

/// `ssh` options that share one login between Mao-Term's connections to the
/// same server (`ControlMaster`), or nothing where that can't work (Windows).
pub fn shared_login_options() -> Vec<String> {
    platform::control_path()
        .map(|path| {
            vec![
                "-o".to_owned(),
                "ControlMaster=auto".to_owned(),
                "-o".to_owned(),
                format!("ControlPath={}", path.display()),
                "-o".to_owned(),
                "ControlPersist=60".to_owned(),
            ]
        })
        .unwrap_or_default()
}

/// Creates `ssh_dir` and an empty `config` in it if they are missing (private
/// permissions on Unix), and returns the config's path. Never overwrites.
pub fn ensure_config(ssh_dir: &Path) -> std::io::Result<PathBuf> {
    let path = ssh_dir.join("config");
    if !ssh_dir.is_dir() {
        platform::create_private_dir(ssh_dir)?;
    }
    match platform::create_private_file(&path) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => Err(e),
        _ => Ok(path),
    }
}

/// All hosts: config hosts in file order, then known hosts not already listed.
/// Missing files give no hosts; unreadable ones are logged and skipped.
pub fn load(ssh_dir: &Path) -> Vec<Host> {
    let home = ssh_dir.parent().unwrap_or(ssh_dir);
    let lines = config::flatten(&ssh_dir.join("config"), ssh_dir, home);
    let mut hosts = config::hosts(&lines);
    let known = read(&ssh_dir.join("known_hosts"))
        .map(|text| known_hosts::parse(&text))
        .unwrap_or_default();
    for (name, port) in known {
        let listed = hosts.iter().any(|h| {
            h.alias.eq_ignore_ascii_case(&name)
                || h.hostname
                    .as_deref()
                    .is_some_and(|n| n.eq_ignore_ascii_case(&name))
        });
        if !listed {
            hosts.push(Host {
                alias: name,
                hostname: None,
                user: None,
                port,
                origin: Origin::KnownHost,
            });
        }
    }
    hosts
}

/// Reads a text file: `None` when missing, lossy UTF-8, BOM stripped.
fn read(path: &Path) -> Option<String> {
    match std::fs::read(path) {
        Ok(bytes) => {
            let text = String::from_utf8_lossy(&bytes);
            Some(text.strip_prefix('\u{feff}').unwrap_or(&text).to_owned())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            tracing::warn!("cannot read {}: {e}", path.display());
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mao-ssh-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn ensure_config_creates_once_and_never_clobbers() {
        let dir = temp_dir("ensure").join(".ssh");
        let path = ensure_config(&dir).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&dir), 0o700);
            assert_eq!(mode(&path), 0o600);
        }
        std::fs::write(&path, "Host keep\n").unwrap();
        ensure_config(&dir).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "Host keep\n");
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
    }

    #[test]
    fn missing_folder_has_no_hosts() {
        assert!(load(Path::new("/definitely/not/here/.ssh")).is_empty());
    }

    #[test]
    fn config_then_known_hosts_without_duplicates() {
        let dir = temp_dir("load");
        std::fs::write(
            dir.join("config"),
            "Host web1\r\n  HostName 10.0.0.5\r\n  User root\r\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("known_hosts"),
            "10.0.0.5 ssh-ed25519 AAAA\ngithub.com ssh-ed25519 AAAA\n[db.lan]:2222 ssh-rsa AAAA\n",
        )
        .unwrap();
        let hosts = load(&dir);
        let names: Vec<&str> = hosts.iter().map(|h| h.alias.as_str()).collect();
        assert_eq!(names, ["web1", "github.com", "db.lan"]);
        assert_eq!(hosts[0].target(), "root@10.0.0.5");
        assert_eq!(hosts[2].target(), "db.lan:2222");
        assert_eq!(hosts[1].origin, Origin::KnownHost);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
