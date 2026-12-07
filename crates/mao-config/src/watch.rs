//! Loads `config.toml` again whenever it (or a theme file) changes, so every
//! open Mao-Term window follows the file instead of keeping its own copy.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

use notify::{RecursiveMode, Watcher};

use crate::{CONFIG_FILE_NAME, Config, ConfigError};

/// Saves come in bursts (temp file, rename) and a slider drag writes many
/// times: coalesce them.
const DEBOUNCE: Duration = Duration::from_millis(150);

/// Watches the config folder. Dropping it stops the watcher and the worker.
pub struct ConfigWatcher {
    _watcher: notify::RecommendedWatcher,
}

impl ConfigWatcher {
    /// Watches `dir` (the config folder, created if missing) and calls
    /// `on_change` on a worker thread with every reload of `dir/config.toml`.
    pub fn start(
        dir: PathBuf,
        on_change: impl Fn(Result<Config, ConfigError>) + Send + 'static,
    ) -> notify::Result<Self> {
        std::fs::create_dir_all(&dir).map_err(notify::Error::io)?;
        let (tx, rx) = mpsc::channel::<()>();
        let path = dir.join(CONFIG_FILE_NAME);
        std::thread::Builder::new()
            .name("config-watch".into())
            .spawn(move || {
                while rx.recv().is_ok() {
                    loop {
                        match rx.recv_timeout(DEBOUNCE) {
                            Ok(()) => {}
                            Err(RecvTimeoutError::Timeout) => break,
                            Err(RecvTimeoutError::Disconnected) => return,
                        }
                    }
                    on_change(Config::load_from(&path).and_then(theme_resolves));
                }
            })
            .map_err(notify::Error::io)?;
        let mut watcher =
            notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
                if let Ok(event) = res
                    && !matches!(event.kind, notify::EventKind::Access(_))
                    && event.paths.iter().any(|p| is_config_file(p))
                {
                    let _ = tx.send(());
                }
            })?;
        // Recursive for `themes/`; the folder holds nothing else of size.
        watcher.watch(&dir, RecursiveMode::Recursive)?;
        Ok(Self { _watcher: watcher })
    }
}

/// Rejects a config whose named theme cannot be loaded (e.g. a theme file
/// saved half-edited): the caller keeps its colors instead of falling back
/// to the default theme.
fn theme_resolves(config: Config) -> Result<Config, ConfigError> {
    match config.theme_name() {
        Some(name) if crate::themes::find(name).is_none() => {
            Err(ConfigError::UnknownTheme(name.to_owned()))
        }
        _ => Ok(config),
    }
}

/// `config.toml` itself or a `.toml` file in `themes/`.
fn is_config_file(path: &Path) -> bool {
    if path.file_name().is_some_and(|n| n == CONFIG_FILE_NAME) {
        return true;
    }
    path.extension().is_some_and(|e| e == "toml")
        && path
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|n| n == "themes")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use std::time::Instant;

    #[test]
    fn filters_relevant_files() {
        assert!(is_config_file(Path::new("/c/mao-term/config.toml")));
        assert!(is_config_file(Path::new("/c/mao-term/themes/mine.toml")));
        assert!(!is_config_file(Path::new("/c/mao-term/config.toml.tmp")));
        assert!(!is_config_file(Path::new("/c/mao-term/other.toml")));
        assert!(!is_config_file(Path::new("/c/mao-term/themes/readme.md")));
    }

    #[test]
    fn reloads_on_change() {
        let dir = std::env::temp_dir().join(format!("mao-config-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::clone(&seen);
        let watcher = ConfigWatcher::start(dir.clone(), move |c| {
            sink.lock()
                .expect("invariant: lock not poisoned")
                .push(c.map(|c| c.window.opacity).map_err(|e| e.to_string()));
        })
        .unwrap();
        crate::edit::set(
            &dir.join(CONFIG_FILE_NAME),
            "window",
            "opacity",
            crate::edit::Value::Float(0.4),
        )
        .unwrap();
        let start = Instant::now();
        loop {
            let got = seen.lock().unwrap().clone();
            if got
                .iter()
                .any(|r| matches!(r, Ok(o) if (o - 0.4).abs() < 1e-6))
            {
                break;
            }
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "no reload: {got:?}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        // Stop watching first: Windows cannot delete a watched folder.
        drop(watcher);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
