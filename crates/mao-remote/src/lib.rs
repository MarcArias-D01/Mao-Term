//! A data channel to an SSH server for the side panels: a background `ssh`
//! running a small POSIX script (`agent.sh`) that answers requests (list a
//! folder, read a file, system metrics, processes) on stdin/stdout.
//! Nothing is installed on the server. See ADR 0009 and
//! `docs/specs/remote-sessions.md`.

pub mod parse;
mod platform;

use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};

/// The script the server runs.
pub const AGENT: &str = include_str!("agent.sh");

/// What to ask the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// The user's home folder.
    Home,
    /// Entries of a folder.
    List(String),
    /// At most `max` bytes of a file.
    Read { path: String, max: u64 },
    /// What a file gained past byte `offset` (at most `max` bytes): the reply
    /// is the file's size on one line, then the new bytes in base64 (none if
    /// the file isn't longer than `offset`). See [`parse::tail`].
    Tail { path: String, offset: u64, max: u64 },
    /// CPU, memory, swap, uptime, network, disks, OS, host name (Linux `/proc`).
    Sys,
    /// Processes, with the working folders the user may see.
    Ps,
    /// The login shell's name (`bash`, `zsh`, `fish`…).
    Shell,
    /// Installs the shell integration: `files` into `~/.config/mao-term/`, and
    /// `line` in a marked block of `rc` (relative to `$HOME`).
    Install {
        rc: String,
        line: String,
        files: Vec<(String, Vec<u8>)>,
    },
    /// Takes the integration out of `rc` again (exactly, if untouched).
    Uninstall { rc: String },
}

impl Request {
    fn line(&self, id: u64) -> String {
        match self {
            Self::Home => format!("{id} home"),
            Self::List(path) => format!("{id} ls {path}"),
            Self::Read { path, max } => format!("{id} cat {max} {path}"),
            Self::Tail { path, offset, max } => format!("{id} tail {offset} {max} {path}"),
            Self::Sys => format!("{id} sys"),
            Self::Ps => format!("{id} ps"),
            Self::Shell => format!("{id} shell"),
            Self::Install { rc, line, files } => {
                let mut out = format!(
                    "{id} install {rc} {}",
                    parse::base64_encode(line.as_bytes())
                );
                for (name, data) in files {
                    out.push_str(&format!(" {name}={}", parse::base64_encode(data)));
                }
                out
            }
            Self::Uninstall { rc } => format!("{id} uninstall {rc}"),
        }
    }
}

/// Why the channel closed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Closed {
    /// The server wants a password or a key we can't use without asking
    /// (the channel never prompts).
    NeedsKeyLogin,
    /// Anything else, with `ssh`'s last error line.
    Failed(String),
    /// Closed by us, or the server went away cleanly.
    Ended,
}

/// What the channel reports (from its reader thread).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Logged in and the script runs: requests are answered from now on.
    Ready,
    /// The answer to request `id`. `ok` = the command succeeded.
    Reply {
        id: u64,
        request: Request,
        ok: bool,
        body: String,
    },
    Closed(Closed),
}

/// A running channel. Dropping it ends the `ssh` process.
pub struct Channel {
    child: Child,
    stdin: ChildStdin,
    next_id: u64,
    /// Requests sent and not answered yet (the reader thread pairs replies).
    pending: Arc<Mutex<Vec<(u64, Request)>>>,
}

impl Channel {
    /// Connects to `host` (an alias from `~/.ssh/config` works) with the
    /// system's `ssh`, never prompting: keys or an agent are needed.
    /// `config` replaces `~/.ssh/config` (`ssh -F`, for tests); `options`
    /// go before the host (e.g. a shared `ControlPath`).
    pub fn ssh(
        host: &str,
        config: Option<&std::path::Path>,
        options: &[String],
        on: impl Fn(Event) + Send + 'static,
    ) -> std::io::Result<Self> {
        let mut cmd = Command::new("ssh");
        if let Some(file) = config {
            cmd.arg("-F").arg(file);
        }
        cmd.args(options);
        cmd.args([
            "-T",
            "-o",
            "BatchMode=yes",
            "-o",
            "ConnectTimeout=10",
            "-o",
            "ServerAliveInterval=15",
            "--",
            host,
            "sh",
            "-s",
        ]);
        Self::spawn(cmd, on)
    }

    /// Runs the script through `cmd` (which must read a POSIX script on
    /// stdin, like `ssh host sh -s` or, in tests, `sh -s`).
    pub fn spawn(mut cmd: Command, on: impl Fn(Event) + Send + 'static) -> std::io::Result<Self> {
        platform::no_console(&mut cmd);
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| std::io::Error::other("no stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| std::io::Error::other("no stdout"))?;
        let stderr = child.stderr.take();
        let nonce = nonce();
        writeln!(stdin, "MAO_NONCE={nonce}")?;
        stdin.write_all(AGENT.as_bytes())?;
        stdin.flush()?;

        let pending: Arc<Mutex<Vec<(u64, Request)>>> = Arc::default();
        let errors: Arc<Mutex<String>> = Arc::default();
        if let Some(mut err) = stderr {
            let errors = errors.clone();
            let _ = std::thread::Builder::new()
                .name("remote-stderr".into())
                .spawn(move || {
                    let mut text = String::new();
                    let _ = err.read_to_string(&mut text);
                    if let Ok(mut e) = errors.lock() {
                        *e = text;
                    }
                });
        }
        let reader_pending = pending.clone();
        let _ = std::thread::Builder::new()
            .name("remote-reader".into())
            .spawn(move || {
                read_replies(BufReader::new(stdout), &nonce, &reader_pending, &on);
                // stdout closed: give stderr a moment to be fully read.
                std::thread::sleep(std::time::Duration::from_millis(50));
                let text = errors.lock().map(|e| e.clone()).unwrap_or_default();
                on(Event::Closed(close_reason(&text)));
            });
        Ok(Self {
            child,
            stdin,
            next_id: 1,
            pending,
        })
    }

    /// Sends a request; its [`Event::Reply`] carries the returned id.
    pub fn request(&mut self, request: Request) -> std::io::Result<u64> {
        let id = self.next_id;
        self.next_id += 1;
        let line = request.line(id);
        if line.contains('\n') {
            return Err(std::io::Error::other(
                "paths with line breaks are not supported",
            ));
        }
        if let Ok(mut p) = self.pending.lock() {
            p.push((id, request));
        }
        writeln!(self.stdin, "{line}")?;
        self.stdin.flush()?;
        Ok(id)
    }
}

impl Drop for Channel {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A random token for this channel's frame markers.
fn nonce() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
    );
    format!("{:016x}", h.finish())
}

/// Splits the script's output into replies.
fn read_replies(
    out: impl BufRead,
    nonce: &str,
    pending: &Mutex<Vec<(u64, Request)>>,
    on: &(impl Fn(Event) + Send),
) {
    let ready = format!("@@mao-{nonce}-ready");
    let begin = format!("@@mao-{nonce}-begin ");
    let end = format!("@@mao-{nonce}-end ");
    let mut current: Option<(u64, String)> = None;
    for line in out.lines() {
        let Ok(line) = line else {
            break;
        };
        if line == ready {
            on(Event::Ready);
        } else if let Some(id) = line.strip_prefix(begin.as_str()) {
            current = id.trim().parse().ok().map(|id| (id, String::new()));
        } else if let Some(rest) = line.strip_prefix(end.as_str()) {
            let mut parts = rest.split_whitespace();
            let id: Option<u64> = parts.next().and_then(|s| s.parse().ok());
            let ok = parts.next() == Some("0");
            if let (Some((cur, body)), Some(id)) = (current.take(), id)
                && cur == id
            {
                let request = pending.lock().ok().and_then(|mut p| {
                    let i = p.iter().position(|(pid, _)| *pid == id)?;
                    Some(p.remove(i).1)
                });
                if let Some(request) = request {
                    on(Event::Reply {
                        id,
                        request,
                        ok,
                        body,
                    });
                }
            }
        } else if let Some((_, body)) = current.as_mut() {
            body.push_str(&line);
            body.push('\n');
        }
    }
}

/// What `ssh`'s stderr says about why it stopped.
fn close_reason(stderr: &str) -> Closed {
    let last = stderr
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    if stderr.contains("Permission denied") || stderr.contains("Too many authentication failures") {
        Closed::NeedsKeyLogin
    } else if last.is_empty() {
        Closed::Ended
    } else {
        Closed::Failed(last.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // The channel tests need a POSIX `sh`, so their helpers are Unix-only too
    // (unused code fails clippy on Windows).
    #[cfg(unix)]
    use std::sync::mpsc;
    #[cfg(unix)]
    use std::time::Duration;

    /// The script run by a local `sh`, as `ssh host sh -s` would run it.
    #[cfg(unix)]
    fn local() -> (Channel, mpsc::Receiver<Event>) {
        let (tx, rx) = mpsc::channel();
        let mut cmd = Command::new("sh");
        cmd.arg("-s");
        let ch = Channel::spawn(cmd, move |e| {
            let _ = tx.send(e);
        })
        .expect("sh runs");
        (ch, rx)
    }

    #[cfg(unix)]
    fn next(rx: &mpsc::Receiver<Event>) -> Event {
        rx.recv_timeout(Duration::from_secs(10)).expect("an event")
    }

    #[cfg(unix)]
    fn reply(rx: &mpsc::Receiver<Event>) -> (Request, bool, String) {
        loop {
            if let Event::Reply {
                request, ok, body, ..
            } = next(rx)
            {
                return (request, ok, body);
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn answers_requests_in_order() {
        let (mut ch, rx) = local();
        assert_eq!(next(&rx), Event::Ready);

        ch.request(Request::Home).unwrap();
        let (req, ok, body) = reply(&rx);
        assert_eq!(req, Request::Home);
        assert!(ok);
        assert_eq!(body.trim(), std::env::var("HOME").unwrap_or_default());

        let dir = std::env::temp_dir().join(format!("mao-remote-ls {}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sub dir")).unwrap();
        std::fs::write(dir.join(".hidden"), "x").unwrap();
        std::fs::write(dir.join("@@mao-end 1 0"), "tricky name").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.join("gone"), dir.join("broken")).unwrap();
        ch.request(Request::List(dir.display().to_string()))
            .unwrap();
        let (_, ok, body) = reply(&rx);
        assert!(ok, "{body}");
        let mut entries = parse::list(&body);
        entries.sort_by(|a, b| a.name.cmp(&b.name));
        let names: Vec<(&str, bool)> = entries
            .iter()
            .map(|e| (e.name.as_str(), e.is_dir))
            .collect();
        // A broken symlink is listed (as a file) and doesn't fail the folder.
        assert_eq!(
            names,
            [
                (".hidden", false),
                ("@@mao-end 1 0", false),
                ("broken", false),
                ("sub dir", true)
            ]
        );

        let file = dir.join("bytes.bin");
        std::fs::write(&file, b"\x00\xffhello\n@@mao-end 9 0\n").unwrap();
        ch.request(Request::Read {
            path: file.display().to_string(),
            max: 1000,
        })
        .unwrap();
        let (_, ok, body) = reply(&rx);
        assert!(ok);
        assert_eq!(
            parse::base64(&body).as_deref(),
            Some(&b"\x00\xffhello\n@@mao-end 9 0\n"[..])
        );

        // Following a log: only what was appended past the offset.
        let tail = |ch: &mut Channel, offset: u64, max: u64| {
            ch.request(Request::Tail {
                path: file.display().to_string(),
                offset,
                max,
            })
            .unwrap();
            let (_, ok, body) = reply(&rx);
            assert!(ok, "{body}");
            parse::tail(&body).expect("tail reply")
        };
        assert_eq!(tail(&mut ch, 22, 1000), (22, Vec::new()));
        std::fs::write(&file, b"\x00\xffhello\n@@mao-end 9 0\nmore\n").unwrap();
        assert_eq!(tail(&mut ch, 22, 1000), (27, b"more\n".to_vec()));
        assert_eq!(tail(&mut ch, 22, 2), (27, b"mo".to_vec()));
        // Truncated (rotated): the size says so, nothing is sent.
        assert_eq!(tail(&mut ch, 100, 1000), (27, Vec::new()));

        ch.request(Request::List("/definitely/missing".into()))
            .unwrap();
        let (_, ok, _) = reply(&rx);
        assert!(!ok);
        let _ = std::fs::remove_dir_all(&dir);

        drop(ch);
        loop {
            if let Event::Closed(_) = next(&rx) {
                break;
            }
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn system_metrics_and_processes_parse() {
        let (mut ch, rx) = local();
        assert_eq!(next(&rx), Event::Ready);
        ch.request(Request::Sys).unwrap();
        let (_, _, first) = reply(&rx);
        std::thread::sleep(Duration::from_millis(300));
        ch.request(Request::Sys).unwrap();
        let (_, _, second) = reply(&rx);
        let a = parse::sys(&first).expect("first sample");
        let b = parse::sys(&second).expect("second sample");
        let snap = parse::snapshot(&b, Some(&a), Duration::from_millis(300));
        assert!(snap.mem_total > 0 && snap.mem_used <= snap.mem_total);
        assert!(!snap.cores.is_empty());
        assert!((0.0..=100.0).contains(&snap.cpu));
        assert!(snap.uptime > 0);
        assert!(!snap.host.is_empty() && !snap.os.is_empty());
        assert!(snap.disks.iter().any(|d| d.mount == "/"));

        ch.request(Request::Ps).unwrap();
        let (_, ok, body) = reply(&rx);
        assert!(ok);
        let procs = parse::processes(&body, snap.cores.len());
        let me = std::process::id();
        let mine = procs
            .iter()
            .find(|p| p.pid == me)
            .expect("this test process");
        assert!(mine.cwd.is_some());
        assert!(procs.iter().any(|p| p.parent == Some(me)), "the sh child");
    }

    /// The script with `HOME` pointing at a scratch folder.
    #[cfg(unix)]
    fn local_with_home(home: &std::path::Path) -> (Channel, mpsc::Receiver<Event>) {
        let (tx, rx) = mpsc::channel();
        let mut cmd = Command::new("sh");
        cmd.arg("-s").env("HOME", home).env("SHELL", "/bin/zsh");
        let ch = Channel::spawn(cmd, move |e| {
            let _ = tx.send(e);
        })
        .expect("sh runs");
        assert_eq!(next(&rx), Event::Ready);
        (ch, rx)
    }

    #[cfg(unix)]
    #[test]
    fn install_and_uninstall_restore_the_rc_byte_for_byte() {
        let install = |rc: &str| Request::Install {
            rc: rc.into(),
            line: r#"[[ -o interactive ]] && source "$HOME/.config/mao-term/mao.zsh""#.into(),
            files: vec![
                ("mao.zsh".into(), b"echo hi\n".to_vec()),
                ("oni.txt".into(), b"\x00\xffart".to_vec()),
            ],
        };
        for original in [
            Some("export A=1\n"),
            Some("no final newline"),
            Some(""),
            None,
        ] {
            let home = std::env::temp_dir().join(format!(
                "mao-remote-home-{}-{}",
                std::process::id(),
                original.map_or(9, str::len)
            ));
            let _ = std::fs::remove_dir_all(&home);
            std::fs::create_dir_all(&home).unwrap();
            let rc = home.join(".zshrc");
            if let Some(text) = original {
                std::fs::write(&rc, text).unwrap();
            }
            let (mut ch, rx) = local_with_home(&home);
            ch.request(Request::Shell).unwrap();
            assert_eq!(reply(&rx).2.trim(), "zsh");

            ch.request(install(".zshrc")).unwrap();
            let (_, ok, body) = reply(&rx);
            assert!(ok, "{body}");
            let text = std::fs::read_to_string(&rc).unwrap();
            assert!(
                text.contains("# >>> mao-term integration >>>\n[[ -o interactive ]]"),
                "{text:?}"
            );
            assert_eq!(
                std::fs::read(home.join(".config/mao-term/oni.txt")).unwrap(),
                b"\x00\xffart"
            );
            // Installing twice adds nothing.
            ch.request(install(".zshrc")).unwrap();
            let _ = reply(&rx);
            assert_eq!(std::fs::read_to_string(&rc).unwrap(), text);

            ch.request(Request::Uninstall {
                rc: ".zshrc".into(),
            })
            .unwrap();
            let (_, ok, body) = reply(&rx);
            assert!(ok, "{body}");
            match original {
                Some(o) => assert_eq!(std::fs::read_to_string(&rc).unwrap(), o),
                None => assert!(!rc.exists()),
            }
            assert!(!home.join(".config/mao-term").exists());
            let _ = std::fs::remove_dir_all(&home);
        }
    }

    #[cfg(unix)]
    #[test]
    fn uninstall_keeps_later_edits() {
        let home = std::env::temp_dir().join(format!("mao-remote-edit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let rc = home.join(".bashrc");
        std::fs::write(&rc, "a\n").unwrap();
        let (mut ch, rx) = local_with_home(&home);
        ch.request(Request::Install {
            rc: ".bashrc".into(),
            line: "true".into(),
            files: vec![],
        })
        .unwrap();
        let _ = reply(&rx);
        let mut text = std::fs::read_to_string(&rc).unwrap();
        text.push_str("b\n");
        std::fs::write(&rc, &text).unwrap();
        ch.request(Request::Uninstall {
            rc: ".bashrc".into(),
        })
        .unwrap();
        let _ = reply(&rx);
        assert_eq!(std::fs::read_to_string(&rc).unwrap(), "a\nb\n");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn close_reasons() {
        assert_eq!(
            close_reason("me@h: Permission denied (publickey,password).\n"),
            Closed::NeedsKeyLogin
        );
        assert_eq!(
            close_reason("ssh: Could not resolve hostname nope: Name or service not known\n"),
            Closed::Failed(
                "ssh: Could not resolve hostname nope: Name or service not known".into()
            )
        );
        assert_eq!(close_reason(""), Closed::Ended);
    }
}
