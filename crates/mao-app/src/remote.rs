//! Data channels to the servers panes are connected to: one per host, opened
//! only while a panel needs that server, closed 30 s after the last use.
//! See `docs/specs/remote-sessions.md`.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use mao_remote::parse::{self, Entry, Metrics};
use mao_remote::{Channel, Closed, Event, Request};
use mao_sysmon::{ProcInfo, Snapshot};

/// How often metrics/processes are asked for while a panel shows them.
const SAMPLE: Duration = Duration::from_secs(2);
/// A channel nobody needs is closed after this long.
const IDLE: Duration = Duration::from_secs(30);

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
}

impl Needs {
    fn wants(&self, host: &str) -> bool {
        self.sys.as_deref() == Some(host)
            || self.files.as_deref() == Some(host)
            || self.ps.iter().any(|h| h == host)
    }
}

/// A folder listing, or why it failed.
pub type Listing = Result<Vec<Entry>, String>;

struct Conn {
    channel: Option<Channel>,
    state: State,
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
    /// Files read for the document viewer, waiting to be opened.
    reads: Vec<(String, Result<Vec<u8>, String>)>,
}

impl Conn {
    fn new(now: Instant) -> Self {
        Self {
            channel: None,
            state: State::Closed,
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
            reads: Vec::new(),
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

/// The channels, keyed by host (as typed after `ssh`).
#[derive(Default)]
pub struct Remotes {
    conns: HashMap<String, Conn>,
}

impl Remotes {
    /// Opens/closes channels for `needs` and sends the requests that are
    /// due. `on` delivers the channels' events (to the event loop). Returns
    /// when to call again (`None` = nothing to do: no timer).
    pub fn sync(
        &mut self,
        needs: &Needs,
        now: Instant,
        on: &(impl Fn(String, Event) + Clone + Send + 'static),
    ) -> Option<Instant> {
        for host in needs.sys.iter().chain(&needs.ps).chain(&needs.files) {
            let conn = self
                .conns
                .entry(host.clone())
                .or_insert_with(|| Conn::new(now));
            conn.last_needed = now;
            if conn.state == State::Closed {
                let host2 = host.clone();
                let on = on.clone();
                // `MAO_SSH_DIR` (tests) also stands in for `~/.ssh/config` here.
                let config = std::env::var_os("MAO_SSH_DIR")
                    .map(|d| std::path::PathBuf::from(d).join("config"));
                match Channel::ssh(host, config.as_deref(), move |e| on(host2.clone(), e)) {
                    Ok(ch) => {
                        conn.channel = Some(ch);
                        conn.state = State::Connecting;
                        tracing::debug!(host, "remote channel opening");
                    }
                    Err(e) => conn.state = State::Failed(format!("cannot run ssh: {e}")),
                }
            }
        }
        let mut wake: Option<Instant> = None;
        let mut soon = |t: Instant| wake = Some(wake.map_or(t, |w| w.min(t)));
        self.conns.retain(|host, conn| {
            if needs.wants(host) {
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
            }
            Event::Reply {
                request, ok, body, ..
            } => match request {
                Request::Home => conn.home = Some(body.trim().to_owned()),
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
                    conn.listings.insert(path, listing);
                }
                Request::Read { path, .. } => {
                    let data = if ok {
                        parse::base64(&body).ok_or_else(|| "garbled reply".to_owned())
                    } else {
                        Err("cannot read it".to_owned())
                    };
                    conn.reads.push((path, data));
                }
            },
            Event::Closed(reason) => {
                conn.channel = None;
                conn.sys_in_flight = false;
                conn.ps_in_flight = false;
                conn.listing.clear();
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

    /// Reads a file (up to `max` bytes) for the viewer; see [`Self::take_reads`].
    pub fn read(&mut self, host: &str, path: &str, max: u64) -> bool {
        self.conns.get_mut(host).is_some_and(|c| {
            c.state == State::Ready
                && c.send(Request::Read {
                    path: path.to_owned(),
                    max,
                })
        })
    }

    /// Files read since the last call: (path, contents or error).
    pub fn take_reads(&mut self, host: &str) -> Vec<(String, Result<Vec<u8>, String>)> {
        self.conns
            .get_mut(host)
            .map(|c| std::mem::take(&mut c.reads))
            .unwrap_or_default()
    }

    /// Forgets a folder's listing (F5 / re-expanding refreshes it).
    pub fn forget_listing(&mut self, host: &str, path: &str) {
        if let Some(conn) = self.conns.get_mut(host) {
            conn.listings.remove(path);
        }
    }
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
