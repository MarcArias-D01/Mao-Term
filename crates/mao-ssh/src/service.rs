//! Loads the hosts on a worker thread, and again whenever `~/.ssh` changes.

use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::Duration;

use notify::{RecursiveMode, Watcher};

use crate::Host;

/// Editors save in bursts (temp file, rename, chmod): coalesce them.
const DEBOUNCE: Duration = Duration::from_millis(150);

/// Keeps the host list fresh. Dropping it stops the worker and the watcher.
pub struct HostService {
    tx: Sender<()>,
    watcher: Option<notify::RecommendedWatcher>,
    dir: PathBuf,
}

impl HostService {
    /// Loads `ssh_dir` at once (in the background) and calls `on_hosts` with
    /// every (re)load.
    pub fn start(ssh_dir: PathBuf, on_hosts: impl Fn(Vec<Host>) + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel::<()>();
        let dir = ssh_dir.clone();
        let _ = std::thread::Builder::new()
            .name("ssh-hosts".into())
            .spawn(move || {
                while rx.recv().is_ok() {
                    loop {
                        match rx.recv_timeout(DEBOUNCE) {
                            Ok(()) => {}
                            Err(RecvTimeoutError::Timeout) => break,
                            Err(RecvTimeoutError::Disconnected) => return,
                        }
                    }
                    on_hosts(crate::load(&dir));
                }
            });
        let watch_tx = tx.clone();
        let mut service = Self {
            tx,
            watcher: notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
                if res.is_ok_and(|e| !matches!(e.kind, notify::EventKind::Access(_))) {
                    let _ = watch_tx.send(());
                }
            })
            .map_err(|e| tracing::warn!("cannot watch the SSH folder: {e}"))
            .ok(),
            dir: ssh_dir,
        };
        service.watch();
        service.reload();
        service
    }

    /// Loads again (e.g. after creating `~/.ssh`, which wasn't watched yet).
    pub fn reload(&mut self) {
        self.watch();
        let _ = self.tx.send(());
    }

    fn watch(&mut self) {
        if !self.dir.is_dir() {
            return;
        }
        if let Some(w) = self.watcher.as_mut() {
            // Recursive: `Include conf.d/*` is common. Watching again is a no-op.
            if let Err(e) = w.watch(&self.dir, RecursiveMode::Recursive) {
                tracing::warn!("cannot watch {}: {e}", self.dir.display());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_and_reloads_on_change() {
        let dir = std::env::temp_dir().join(format!("mao-ssh-svc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config"), "Host one\n").unwrap();
        let (tx, rx) = mpsc::channel();
        let _service = HostService::start(dir.clone(), move |hosts| {
            let _ = tx.send(hosts.into_iter().map(|h| h.alias).collect::<Vec<_>>());
        });
        let wait = Duration::from_secs(5);
        assert_eq!(rx.recv_timeout(wait).unwrap(), ["one"]);
        std::fs::write(dir.join("config"), "Host one two\n").unwrap();
        // Possibly several reloads for one save; the last one has both.
        let mut last = Vec::new();
        while let Ok(names) = rx.recv_timeout(Duration::from_millis(800)) {
            last = names;
        }
        assert_eq!(last, ["one", "two"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
