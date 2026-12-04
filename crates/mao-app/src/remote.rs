//! Data channels to the servers panes are connected to: one per host, opened
//! only while a panel needs that server, closed 30 s after the last use.
//! See `docs/specs/remote-sessions.md`.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use mao_remote::parse::{self, Cksum, Entry, Metrics, ReadFile};
use mao_remote::{Channel, Closed, Event, Request};
use mao_sysmon::{ProcInfo, Snapshot};

/// How often metrics/processes are asked for while a panel shows them.
const SAMPLE: Duration = Duration::from_secs(2);
/// How often the folders the file tree shows are listed again (a server has
/// no watcher: new files show up within this long).
const RELIST: Duration = Duration::from_secs(3);
/// Raw bytes per `put` line when saving (48 KiB of base64: short enough for
/// any shell's `read`, a multiple of 3 so each line decodes on its own).
const PUT_CHUNK: usize = 36 * 1024;
/// How often a server file shown in a document pane is checked for growth.
const FOLLOW: Duration = Duration::from_secs(2);
/// A channel nobody needs is closed after this long.
const IDLE: Duration = Duration::from_secs(30);
/// With a shared login, the channel waits this long before its first try, so
/// the pane's own `ssh` (the one the user logs in with) creates the shared
/// connection first and the channel reuses it.
const SHARED_GRACE: Duration = Duration::from_secs(3);
/// With a shared login, a channel that couldn't log in tries again this often
/// (the user may have been typing a password in the pane meanwhile).
const SHARED_RETRY: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Connecting,
    Ready,
    NeedsKeyLogin,
    Failed(String),
    /// Closed (idle or the server went away); reopened when needed again.
    Closed,
}

/// What the panels need from the servers right now.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Needs {
    /// Metrics of this host (the monitor shows it).
    pub sys: Option<String>,
    /// Processes of these hosts (agents panel, or the monitor's list).
    pub ps: Vec<String>,
    /// Folder listings of this host (the file tree shows it).
    pub files: Option<String>,
    /// The folders of `files`'s tree on screen (listed again every few seconds).
    pub dirs: Vec<String>,
    /// Server files shown in document panes: (host, path), followed like `tail -f`.
    pub follow: Vec<(String, String)>,
}

impl Needs {
    fn wants(&self, host: &str) -> bool {
        self.sys.as_deref() == Some(host)
            || self.files.as_deref() == Some(host)
            || self.ps.iter().any(|h| h == host)
            || self.follow.iter().any(|(h, _)| h == host)
    }
}

/// A server file the viewer shows, checked for what was appended.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Follow {
    /// Bytes of the file the viewer has: the next check starts here.
    offset: u64,
    /// Never more than this in the copy (the viewer's limit for server files).
    limit: u64,
    /// The file shrank (rotated, rewritten): the next answer replaces the copy.
    restart: bool,
    in_flight: bool,
    next: Instant,
    /// `cksum` of what the viewer has (= the server version an edit starts
    /// from): a save only replaces the file if it is still this.
    sum: Cksum,
}

/// A save of a server file, waiting or under way.
struct Upload {
    path: String,
    version: u64,
    bytes: Vec<u8>,
    /// Replace whatever is on the server (the user chose to after a conflict).
    overwrite: bool,
}

/// Why a server file wasn't saved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveError {
    /// Changed on the server since it was read.
    Conflict,
    Failed(String),
}

/// How a save ended (for the document pane showing `path`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    pub path: String,
    /// The edit version the pane asked to save.
    pub version: u64,
    /// The bytes now on the server (for the local copy), or why not.
    pub result: Result<Vec<u8>, SaveError>,
}

/// New contents of a followed server file, for its local copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grown {
    pub path: String,
    /// `true`: `bytes` is the whole file (it shrank); else it is appended.
    pub replace: bool,
    pub bytes: Vec<u8>,
}

/// A folder listing, or why it failed.
pub type Listing = Result<Vec<Entry>, String>;

struct Conn {
    channel: Option<Channel>,
    state: State,
    /// When the host was first needed, and when the channel last closed.
    since: Instant,
    closed_at: Option<Instant>,
    last_needed: Instant,
    next_sample: Instant,
    sys_in_flight: bool,
    ps_in_flight: bool,
    metrics: Metrics,
    /// Latest metrics (without processes) and processes.
    snap: Option<Snapshot>,
    procs: Option<Arc<Vec<ProcInfo>>>,
    /// The user's home on the server.
    home: Option<String>,
    listings: HashMap<String, Listing>,
    /// Listings asked for and not answered yet.
    listing: Vec<String>,
    /// Listings that changed since the tree last took them.
    updated: HashSet<String>,
    next_relist: Instant,
    /// Files read for the document viewer, waiting to be opened.
    reads: Vec<(String, Result<ReadFile, String>)>,
    /// The save under way (one at a time: the agent keeps its state) and
    /// those waiting for it.
    uploading: Option<Upload>,
    uploads: VecDeque<Upload>,
    /// Saves that ended, for the document panes.
    saved: Vec<Saved>,
    /// Files read for the viewer, by path, followed while shown.
    follows: HashMap<String, Follow>,
    /// What followed files gained, waiting to be written to their copies.
    grown: Vec<Grown>,
    /// The server's login shell (`bash`, `zsh`…), once known.
    shell: Option<String>,
    /// Requests waiting for the channel to be ready (it opens for them).
    queue: Vec<Request>,
    /// Results of installing/removing the integration: (ok, message).
    notices: Vec<(bool, String)>,
}

impl Conn {
    fn new(now: Instant) -> Self {
        Self {
            channel: None,
            state: State::Closed,
            since: now,
            closed_at: None,
            last_needed: now,
            next_sample: now,
            sys_in_flight: false,
            ps_in_flight: false,
            metrics: Metrics::default(),
            snap: None,
            procs: None,
            home: None,
            listings: HashMap::new(),
            listing: Vec::new(),
            updated: HashSet::new(),
            next_relist: now + RELIST,
            reads: Vec::new(),
            uploading: None,
            uploads: VecDeque::new(),
            saved: Vec::new(),
            follows: HashMap::new(),
            grown: Vec::new(),
            shell: None,
            queue: Vec::new(),
            notices: Vec::new(),
        }
    }

    /// Sends what waited for the channel.
    fn flush(&mut self) {
        for req in std::mem::take(&mut self.queue) {
            self.send(req);
        }
    }

    /// Sends `req` now if the channel is ready, else when it is.
    fn queue(&mut self, req: Request) {
        self.queue.push(req);
        if self.state == State::Ready {
            self.flush();
        }
    }

    /// Starts the next waiting save, if none is under way.
    fn next_upload(&mut self) {
        if self.uploading.is_some() {
            return;
        }
        let Some(up) = self.uploads.pop_front() else {
            return;
        };
        let expected = if up.overwrite {
            None
        } else if let Some(f) = self.follows.get(&up.path) {
            Some(f.sum.to_string())
        } else {
            // Never read (shouldn't happen): don't overwrite blindly.
            self.saved.push(Saved {
                path: up.path,
                version: up.version,
                result: Err(SaveError::Failed("read it again first (F5)".into())),
            });
            return self.next_upload();
        };
        let mut sent = Cksum::default();
        sent.update(&up.bytes);
        self.queue(Request::Open(up.path.clone()));
        for chunk in up.bytes.chunks(PUT_CHUNK) {
            self.queue(Request::Put(parse::base64_encode(chunk)));
        }
        self.queue(Request::Commit {
            expected,
            sent: sent.to_string(),
        });
        self.uploading = Some(up);
    }

    /// Ends every save with `msg` (the channel is gone).
    fn fail_uploads(&mut self, msg: &str) {
        self.queue.retain(|r| {
            !matches!(
                r,
                Request::Open(_) | Request::Put(_) | Request::Commit { .. }
            )
        });
        for up in self
            .uploading
            .take()
            .into_iter()
            .chain(self.uploads.drain(..))
        {
            self.saved.push(Saved {
                path: up.path,
                version: up.version,
                result: Err(SaveError::Failed(msg.to_owned())),
            });
        }
    }

    fn send(&mut self, req: Request) -> bool {
        match self.channel.as_mut().map(|c| c.request(req)) {
            Some(Ok(_)) => true,
            Some(Err(e)) => {
                tracing::debug!("remote request failed: {e}");
                false
            }
            None => false,
        }
    }
}

/// Delivers a channel's events (to the event loop).
pub type Notify = Arc<dyn Fn(String, Event) + Send + Sync>;

/// The channels, keyed by host (as typed after `ssh`).
pub struct Remotes {
    conns: HashMap<String, Conn>,
    /// Extra `ssh` options for the channels (a shared login, `[ssh] reuse_login`).
    pub ssh_options: Vec<String>,
    /// Made once: cloning and dropping an `EventLoopProxy` on every tick wakes
    /// the event loop (calloop pings on drop), which spun at 100% CPU while a
    /// timer was set.
    notify: Notify,
}

impl Remotes {
    /// Channels that add `ssh_options` to their `ssh` command and report
    /// through `notify`.
    pub fn new(ssh_options: Vec<String>, notify: Notify) -> Self {
        Self {
            conns: HashMap::new(),
            ssh_options,
            notify,
        }
    }

    /// Opens/closes channels for `needs` and sends the requests that are
    /// due. Returns when to call again (`None` = nothing to do: no timer).
    pub fn sync(&mut self, needs: &Needs, now: Instant) -> Option<Instant> {
        let mut first_wake: Option<Instant> = None;
        let queued: Vec<String> = self
            .conns
            .iter()
            .filter(|(_, c)| !c.queue.is_empty())
            .map(|(h, _)| h.clone())
            .collect();
        for host in needs
            .sys
            .iter()
            .chain(&needs.ps)
            .chain(&needs.files)
            .chain(needs.follow.iter().map(|(h, _)| h))
            .chain(&queued)
        {
            let conn = self
                .conns
                .entry(host.clone())
                .or_insert_with(|| Conn::new(now));
            conn.last_needed = now;
            let shared = !self.ssh_options.is_empty();
            let retry = shared
                && conn.state == State::NeedsKeyLogin
                && conn.closed_at.is_some_and(|t| now >= t + SHARED_RETRY);
            let waiting = shared && conn.channel.is_none() && now < conn.since + SHARED_GRACE;
            if waiting {
                wake_at(&mut first_wake, conn.since + SHARED_GRACE);
            } else if shared
                && conn.state == State::NeedsKeyLogin
                && !retry
                && let Some(t) = conn.closed_at
            {
                wake_at(&mut first_wake, t + SHARED_RETRY);
            }
            if !waiting && (conn.state == State::Closed || retry) {
                let host2 = host.clone();
                let on = self.notify.clone();
                // `MAO_SSH_DIR` (tests) also stands in for `~/.ssh/config` here.
                let config = std::env::var_os("MAO_SSH_DIR")
                    .map(|d| std::path::PathBuf::from(d).join("config"));
                let options = &self.ssh_options;
                match Channel::ssh(host, config.as_deref(), options, move |e| {
                    on(host2.clone(), e)
                }) {
                    Ok(ch) => {
                        conn.channel = Some(ch);
                        conn.state = State::Connecting;
                        tracing::debug!(host, "remote channel opening");
                    }
                    Err(e) => {
                        conn.state = State::Failed(format!("cannot run ssh: {e}"));
                        conn.fail_uploads("cannot run ssh");
                    }
                }
            }
        }
        let mut wake: Option<Instant> = first_wake;
        let mut soon = |t: Instant| wake = Some(wake.map_or(t, |w| w.min(t)));
        self.conns.retain(|host, conn| {
            if needs.wants(host) || !conn.queue.is_empty() || conn.uploading.is_some() {
                return true;
            }
            if now.saturating_duration_since(conn.last_needed) >= IDLE {
                tracing::debug!(host, "remote channel closed (idle)");
                return false;
            }
            if conn.channel.is_some() {
                soon(conn.last_needed + IDLE);
            }
            true
        });
        for (host, conn) in &mut self.conns {
            if conn.state != State::Ready {
                continue;
            }
            conn.flush();
            if needs.files.as_deref() == Some(host.as_str()) {
                if now >= conn.next_relist {
                    // Folders already shown, listed again in place (no flicker).
                    for dir in &needs.dirs {
                        if conn.listings.contains_key(dir)
                            && !conn.listing.contains(dir)
                            && conn.send(Request::List(dir.clone()))
                        {
                            conn.listing.push(dir.clone());
                        }
                    }
                    conn.next_relist = now + RELIST;
                }
                soon(conn.next_relist);
            }
            for (_, path) in needs.follow.iter().filter(|(h, _)| h == host) {
                let Some(f) = conn.follows.get(path) else {
                    continue;
                };
                if f.in_flight {
                    continue;
                }
                if now < f.next {
                    soon(f.next);
                    continue;
                }
                let req = Request::Tail {
                    path: path.clone(),
                    offset: f.offset,
                    max: f.limit.saturating_sub(f.offset),
                };
                let sent = conn.send(req);
                if let Some(f) = conn.follows.get_mut(path) {
                    f.in_flight = sent;
                    f.next = now + FOLLOW;
                    if !sent {
                        soon(f.next);
                    }
                }
            }
            let sys = needs.sys.as_deref() == Some(host.as_str());
            let ps = needs.ps.iter().any(|h| h == host);
            if !sys && !ps {
                continue;
            }
            if now >= conn.next_sample {
                if sys && !conn.sys_in_flight {
                    conn.sys_in_flight = conn.send(Request::Sys);
                }
                if ps && !conn.ps_in_flight {
                    conn.ps_in_flight = conn.send(Request::Ps);
                }
                conn.next_sample = now + SAMPLE;
            }
            soon(conn.next_sample);
        }
        wake
    }

    /// A channel event. Returns whether the panels should redraw.
    pub fn on_event(&mut self, host: &str, event: Event, now: Instant) -> bool {
        let Some(conn) = self.conns.get_mut(host) else {
            return false;
        };
        match event {
            Event::Ready => {
                conn.state = State::Ready;
                conn.next_sample = now;
                conn.send(Request::Home);
                conn.send(Request::Shell);
                conn.flush();
            }
            Event::Reply {
                request, ok, body, ..
            } => match request {
                Request::Home => conn.home = Some(body.trim().to_owned()),
                Request::Shell => conn.shell = Some(body.trim().to_owned()),
                Request::Install { rc, .. } => conn.notices.push(if ok {
                    (true, format!("Integration installed on {host} (~/{rc})."))
                } else {
                    (
                        false,
                        format!("Could not install on {host}: {}", body.trim()),
                    )
                }),
                Request::Uninstall { rc } => conn.notices.push(if ok {
                    (
                        true,
                        format!("Integration removed from {host} (~/{rc} restored)."),
                    )
                } else {
                    (
                        false,
                        format!("Could not uninstall on {host}: {}", body.trim()),
                    )
                }),
                Request::Sys => {
                    conn.sys_in_flight = false;
                    conn.snap = parse::sys(&body).map(|raw| conn.metrics.push(raw, now));
                    if conn.snap.is_none() {
                        conn.state = State::Failed("not a Linux server: no metrics".into());
                    }
                }
                Request::Ps => {
                    conn.ps_in_flight = false;
                    let cores = conn.snap.as_ref().map_or(1, |s| s.cores.len());
                    conn.procs = Some(Arc::new(parse::processes(&body, cores)));
                }
                Request::List(path) => {
                    conn.listing.retain(|p| *p != path);
                    let listing = if ok {
                        Ok(parse::list(&body))
                    } else {
                        Err(body.lines().next().unwrap_or("cannot list").to_owned())
                    };
                    // Unchanged (a periodic relist): nothing to redraw.
                    if conn.listings.get(&path) == Some(&listing) {
                        return false;
                    }
                    conn.updated.insert(path.clone());
                    conn.listings.insert(path, listing);
                }
                Request::Read { path, max } => {
                    let data = if ok {
                        parse::read(&body).ok_or_else(|| "garbled reply".to_owned())
                    } else {
                        Err("cannot read it".to_owned())
                    };
                    if let Ok(file) = &data {
                        let mut sum = Cksum::default();
                        sum.update(&file.bytes);
                        conn.follows.insert(
                            path.clone(),
                            Follow {
                                offset: file.bytes.len() as u64,
                                limit: max,
                                restart: false,
                                in_flight: false,
                                next: now + FOLLOW,
                                sum,
                            },
                        );
                    }
                    conn.reads.push((path, data));
                }
                Request::Open(_) | Request::Put(_) => return false,
                Request::Commit { .. } => {
                    let Some(up) = conn.uploading.take() else {
                        return false;
                    };
                    let result = if ok {
                        // The viewer's copy becomes what was written: follow from there.
                        if let Some(f) = conn.follows.get_mut(&up.path) {
                            f.sum = Cksum::default();
                            f.sum.update(&up.bytes);
                            f.offset = up.bytes.len() as u64;
                            f.restart = false;
                            f.next = now + FOLLOW;
                        }
                        Ok(up.bytes)
                    } else if body.trim() == "conflict" {
                        Err(SaveError::Conflict)
                    } else {
                        let why = body.lines().next().unwrap_or("").trim();
                        Err(SaveError::Failed(if why.is_empty() {
                            "the server refused it".into()
                        } else {
                            why.to_owned()
                        }))
                    };
                    conn.saved.push(Saved {
                        path: up.path,
                        version: up.version,
                        result,
                    });
                    conn.next_upload();
                }
                Request::Tail { path, offset, .. } => {
                    let Some(f) = conn.follows.get_mut(&path) else {
                        return false;
                    };
                    f.in_flight = false;
                    f.next = now + FOLLOW;
                    // Asked before a reload (F5) moved the offset: stale.
                    if offset != f.offset {
                        return false;
                    }
                    let Some((size, bytes)) = ok.then(|| parse::tail(&body)).flatten() else {
                        // Gone for now (rotation in progress): try again later.
                        return false;
                    };
                    if size < offset {
                        f.offset = 0;
                        f.restart = true;
                        f.next = now;
                        return false;
                    }
                    if bytes.is_empty() && !f.restart {
                        return false;
                    }
                    f.offset += bytes.len() as u64;
                    if f.restart {
                        f.sum = Cksum::default();
                    }
                    f.sum.update(&bytes);
                    conn.grown.push(Grown {
                        path,
                        replace: std::mem::take(&mut f.restart),
                        bytes,
                    });
                }
            },
            Event::Closed(reason) => {
                conn.channel = None;
                conn.closed_at = Some(now);
                conn.sys_in_flight = false;
                conn.ps_in_flight = false;
                conn.listing.clear();
                for f in conn.follows.values_mut() {
                    f.in_flight = false;
                }
                conn.fail_uploads("connection lost");
                conn.state = match reason {
                    Closed::NeedsKeyLogin => State::NeedsKeyLogin,
                    Closed::Failed(msg) => State::Failed(msg),
                    Closed::Ended => State::Closed,
                };
                tracing::debug!(host, state = ?conn.state, "remote channel closed");
            }
        }
        true
    }

    pub fn state(&self, host: &str) -> Option<&State> {
        self.conns.get(host).map(|c| &c.state)
    }

    /// The monitor snapshot of `host` (metrics + processes).
    pub fn snapshot(&self, host: &str) -> Option<Snapshot> {
        let conn = self.conns.get(host)?;
        let mut snap = conn.snap.clone()?;
        snap.processes = conn.procs.clone();
        Some(snap)
    }

    pub fn processes(&self, host: &str) -> Option<Arc<Vec<ProcInfo>>> {
        self.conns.get(host)?.procs.clone()
    }

    pub fn home(&self, host: &str) -> Option<&str> {
        self.conns.get(host)?.home.as_deref()
    }

    /// A folder's listing; asks for it (once) when not known yet.
    pub fn listing(&mut self, host: &str, path: &str) -> Option<&Listing> {
        let conn = self.conns.get_mut(host)?;
        if !conn.listings.contains_key(path)
            && conn.state == State::Ready
            && !conn.listing.iter().any(|p| p == path)
            && conn.send(Request::List(path.to_owned()))
        {
            conn.listing.push(path.to_owned());
        }
        conn.listings.get(path)
    }

    /// Sends `req` to `host` as soon as its channel is ready (opening it if
    /// needed, on the next [`Self::sync`]).
    pub fn queue(&mut self, host: &str, req: Request) {
        let conn = self
            .conns
            .entry(host.to_owned())
            .or_insert_with(|| Conn::new(Instant::now()));
        conn.queue.push(req);
        if conn.state == State::Ready {
            conn.flush();
        }
    }

    /// Reads a file (up to `max` bytes) for the viewer; see [`Self::take_reads`].
    pub fn read(&mut self, host: &str, path: &str, max: u64) {
        self.queue(
            host,
            Request::Read {
                path: path.to_owned(),
                max,
            },
        );
    }

    /// The server's login shell name, once known.
    pub fn shell(&self, host: &str) -> Option<&str> {
        self.conns.get(host)?.shell.as_deref()
    }

    /// Install/uninstall results since the last call.
    pub fn take_notices(&mut self, host: &str) -> Vec<(bool, String)> {
        self.conns
            .get_mut(host)
            .map(|c| std::mem::take(&mut c.notices))
            .unwrap_or_default()
    }

    /// Saves `bytes` as the server file `path` (the edit `version` of its
    /// pane), if the file is still the version the viewer has, or in any case
    /// with `overwrite`. The outcome comes back through [`Self::take_saved`].
    pub fn save(&mut self, host: &str, path: &str, bytes: Vec<u8>, version: u64, overwrite: bool) {
        let conn = self
            .conns
            .entry(host.to_owned())
            .or_insert_with(|| Conn::new(Instant::now()));
        conn.uploads.push_back(Upload {
            path: path.to_owned(),
            version,
            bytes,
            overwrite,
        });
        conn.next_upload();
    }

    /// Saves that ended since the last call.
    pub fn take_saved(&mut self, host: &str) -> Vec<Saved> {
        self.conns
            .get_mut(host)
            .map(|c| std::mem::take(&mut c.saved))
            .unwrap_or_default()
    }

    /// Files read since the last call: (path, contents or error).
    pub fn take_reads(&mut self, host: &str) -> Vec<(String, Result<ReadFile, String>)> {
        self.conns
            .get_mut(host)
            .map(|c| std::mem::take(&mut c.reads))
            .unwrap_or_default()
    }

    /// Whether `path`'s listing changed since the last call (the tree takes
    /// the new one).
    pub fn take_updated(&mut self, host: &str, path: &str) -> bool {
        self.conns
            .get_mut(host)
            .is_some_and(|c| c.updated.remove(path))
    }

    /// What followed files gained since the last call.
    pub fn take_grown(&mut self, host: &str) -> Vec<Grown> {
        self.conns
            .get_mut(host)
            .map(|c| std::mem::take(&mut c.grown))
            .unwrap_or_default()
    }

    /// Forgets a folder's listing (F5 / re-expanding refreshes it).
    pub fn forget_listing(&mut self, host: &str, path: &str) {
        if let Some(conn) = self.conns.get_mut(host) {
            conn.listings.remove(path);
        }
    }
}

fn wake_at(slot: &mut Option<Instant>, t: Instant) {
    *slot = Some(slot.map_or(t, |w| w.min(t)));
}

/// One line for a server's channel state, for panel headers.
pub fn state_label(host: &str, state: Option<&State>) -> Option<String> {
    Some(match state? {
        State::Ready => return None,
        State::Connecting | State::Closed => format!("Connecting to {host}…"),
        State::NeedsKeyLogin => {
            format!("{host} needs key-based login for the panels (try: ssh-copy-id {host})")
        }
        State::Failed(msg) => format!("{host}: {msg}"),
    })
}
