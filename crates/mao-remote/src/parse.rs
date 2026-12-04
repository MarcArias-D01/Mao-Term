//! Turning the script's replies into the types the panels already use
//! (`mao_sysmon::Snapshot`, `ProcInfo`) and folder listings.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use mao_sysmon::{DiskInfo, HISTORY, ProcInfo, Snapshot};

/// A folder entry on the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
}

/// `ls -1ApL` output: one name per line, folders end in `/`.
pub fn list(body: &str) -> Vec<Entry> {
    body.lines()
        .filter(|l| !l.is_empty())
        .map(|l| match l.strip_suffix('/') {
            Some(name) => Entry {
                name: name.to_owned(),
                is_dir: true,
            },
            None => Entry {
                name: l.to_owned(),
                is_dir: false,
            },
        })
        .collect()
}

/// Standard base64 with padding, on one line.
pub fn base64_encode(data: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = u32::from_be_bytes([0, b[0], b[1], b[2]]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ABC[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// A `cat` reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadFile {
    /// The whole file's size (more than `bytes` when it was cut at the limit).
    pub size: u64,
    /// The login user may write it.
    pub writable: bool,
    pub bytes: Vec<u8>,
}

/// A `cat` reply: `<size> <w|->`, then base64. `None` if garbled.
pub fn read(body: &str) -> Option<ReadFile> {
    let (head, rest) = body.split_once('\n').unwrap_or((body, ""));
    let mut parts = head.split_whitespace();
    let size = parts.next()?.parse().ok()?;
    let writable = match parts.next()? {
        "w" => true,
        "-" => false,
        _ => return None,
    };
    Some(ReadFile {
        size,
        writable,
        bytes: base64(rest)?,
    })
}

/// POSIX `cksum` (CRC-32/POSIX over the bytes, then their length), kept as
/// it goes so a growing file needn't be read again. Displayed as the
/// agent's `crc.size`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Cksum {
    crc: u32,
    len: u64,
}

impl Cksum {
    pub fn update(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.crc = crc_step(self.crc, b);
        }
        self.len += bytes.len() as u64;
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The value `cksum` prints.
    pub fn value(&self) -> u32 {
        let mut crc = self.crc;
        let mut n = self.len;
        while n != 0 {
            crc = crc_step(crc, (n & 0xff) as u8);
            n >>= 8;
        }
        !crc
    }
}

impl std::fmt::Display for Cksum {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}", self.value(), self.len)
    }
}

/// One byte of the CRC-32/POSIX (polynomial 0x04C11DB7, MSB first).
fn crc_step(crc: u32, byte: u8) -> u32 {
    let mut crc = crc ^ (u32::from(byte) << 24);
    for _ in 0..8 {
        crc = if crc & 0x8000_0000 != 0 {
            (crc << 1) ^ 0x04C1_1DB7
        } else {
            crc << 1
        };
    }
    crc
}

/// A `tail` reply: the file's size and the bytes past the asked offset.
/// `None` if the reply is garbled.
pub fn tail(body: &str) -> Option<(u64, Vec<u8>)> {
    let (size, rest) = body.split_once('\n').unwrap_or((body, ""));
    Some((size.trim().parse().ok()?, base64(rest)?))
}

/// Decodes base64 (line breaks allowed). `None` if it isn't base64.
pub fn base64(text: &str) -> Option<Vec<u8>> {
    let value = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    let clean: Vec<u8> = text
        .bytes()
        .filter(|c| !c.is_ascii_whitespace() && *c != b'=')
        .collect();
    let mut out = Vec::with_capacity(clean.len() * 3 / 4);
    for chunk in clean.chunks(4) {
        let mut n = 0u32;
        for (i, &c) in chunk.iter().enumerate() {
            n |= value(c)? << (18 - 6 * i);
        }
        let bytes = n.to_be_bytes();
        match chunk.len() {
            4 => out.extend_from_slice(&bytes[1..4]),
            3 => out.extend_from_slice(&bytes[1..3]),
            2 => out.push(bytes[1]),
            _ => return None,
        }
    }
    Some(out)
}

/// One `sys` reply, raw (counters; rates need two samples).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RawSys {
    /// (total, idle) jiffies: the whole machine, then each core.
    pub cpu: (u64, u64),
    pub cores: Vec<(u64, u64)>,
    /// Bytes.
    pub mem_total: u64,
    pub mem_available: u64,
    pub swap_total: u64,
    pub swap_free: u64,
    pub uptime: u64,
    /// Network bytes received/sent since boot, all interfaces but loopback.
    pub net_rx: u64,
    pub net_tx: u64,
    pub disks: Vec<DiskInfo>,
    pub os: String,
    pub host: String,
}

/// Sections of a reply (`##name` lines start them).
fn sections(body: &str) -> HashMap<&str, Vec<&str>> {
    let mut out: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut current = "";
    for line in body.lines() {
        if let Some(name) = line.strip_prefix("##") {
            current = name.trim();
            out.entry(current).or_default();
        } else {
            out.entry(current).or_default().push(line);
        }
    }
    out
}

/// Parses a `sys` reply. `None` when it has no `/proc` data (not Linux).
pub fn sys(body: &str) -> Option<RawSys> {
    let s = sections(body);
    let mut raw = RawSys::default();
    let jiffies = |line: &str| -> (u64, u64) {
        let v: Vec<u64> = line
            .split_whitespace()
            .skip(1)
            .filter_map(|x| x.parse().ok())
            .collect();
        // user nice system idle iowait irq softirq steal: idle + iowait are idle.
        let total = v.iter().take(8).sum();
        let idle = v.get(3).copied().unwrap_or(0) + v.get(4).copied().unwrap_or(0);
        (total, idle)
    };
    for line in s.get("stat")? {
        if line.starts_with("cpu ") {
            raw.cpu = jiffies(line);
        } else if line.starts_with("cpu") {
            raw.cores.push(jiffies(line));
        }
    }
    if raw.cpu.0 == 0 {
        return None;
    }
    for line in s.get("meminfo").into_iter().flatten() {
        let mut parts = line.split_whitespace();
        let key = parts.next().unwrap_or("");
        let kb: u64 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0);
        match key {
            "MemTotal:" => raw.mem_total = kb * 1024,
            "MemAvailable:" => raw.mem_available = kb * 1024,
            "SwapTotal:" => raw.swap_total = kb * 1024,
            "SwapFree:" => raw.swap_free = kb * 1024,
            _ => {}
        }
    }
    raw.uptime = s
        .get("uptime")
        .and_then(|l| l.first())
        .and_then(|l| l.split_whitespace().next())
        .and_then(|v| v.parse::<f64>().ok())
        .map_or(0, |v| v as u64);
    for line in s.get("netdev").into_iter().flatten() {
        let Some((iface, data)) = line.split_once(':') else {
            continue;
        };
        if iface.trim() == "lo" {
            continue;
        }
        let v: Vec<u64> = data
            .split_whitespace()
            .filter_map(|x| x.parse().ok())
            .collect();
        raw.net_rx += v.first().copied().unwrap_or(0);
        raw.net_tx += v.get(8).copied().unwrap_or(0);
    }
    for line in s.get("df").into_iter().flatten().skip(1) {
        let v: Vec<&str> = line.split_whitespace().collect();
        if v.len() < 6 {
            continue;
        }
        let (name, mount) = (v[0], v[5..].join(" "));
        let pseudo = [
            "tmpfs", "devtmpfs", "udev", "overlay", "shm", "none", "efivarfs",
        ];
        if pseudo.contains(&name)
            || ["/proc", "/sys", "/dev", "/run", "/snap"]
                .iter()
                .any(|p| mount == *p || mount.starts_with(&format!("{p}/")))
        {
            continue;
        }
        let kb = |x: &str| x.parse::<u64>().unwrap_or(0) * 1024;
        raw.disks.push(DiskInfo {
            name: name.to_owned(),
            mount,
            total: kb(v[1]),
            available: kb(v[3]),
        });
    }
    raw.os = s
        .get("os")
        .and_then(|l| l.first())
        .map(|l| {
            l.trim_start_matches("PRETTY_NAME=")
                .trim_matches('"')
                .to_owned()
        })
        .unwrap_or_default();
    raw.host = s
        .get("host")
        .and_then(|l| l.first())
        .map(|l| l.trim().to_owned())
        .unwrap_or_default();
    Some(raw)
}

fn percent(cur: (u64, u64), prev: (u64, u64)) -> f32 {
    let total = cur.0.saturating_sub(prev.0);
    let idle = cur.1.saturating_sub(prev.1);
    if total == 0 {
        0.0
    } else {
        (100.0 * (total - idle.min(total)) as f32 / total as f32).clamp(0.0, 100.0)
    }
}

/// A monitor snapshot from a sample and the previous one (`elapsed` apart).
/// Without a previous sample, rates are 0.
pub fn snapshot(cur: &RawSys, prev: Option<&RawSys>, elapsed: Duration) -> Snapshot {
    let secs = elapsed.as_secs_f64().max(0.001);
    let rate = |now: u64, before: u64| (now.saturating_sub(before) as f64 / secs) as u64;
    Snapshot {
        cpu: prev.map_or(0.0, |p| percent(cur.cpu, p.cpu)),
        cores: cur
            .cores
            .iter()
            .enumerate()
            .map(|(i, c)| {
                prev.and_then(|p| p.cores.get(i))
                    .map_or(0.0, |p| percent(*c, *p))
            })
            .collect(),
        frequency_mhz: 0,
        mem_used: cur.mem_total.saturating_sub(cur.mem_available),
        mem_total: cur.mem_total,
        swap_used: cur.swap_total.saturating_sub(cur.swap_free),
        swap_total: cur.swap_total,
        disks: cur.disks.clone(),
        net_rx: prev.map_or(0, |p| rate(cur.net_rx, p.net_rx)),
        net_tx: prev.map_or(0, |p| rate(cur.net_tx, p.net_tx)),
        uptime: cur.uptime,
        os: cur.os.clone(),
        host: cur.host.clone(),
        ..Snapshot::default()
    }
}

/// Keeps the previous sample and the history graphs of one server.
#[derive(Debug, Default)]
pub struct Metrics {
    prev: Option<(RawSys, std::time::Instant)>,
    cpu: Vec<f32>,
    mem: Vec<f32>,
    rx: Vec<u64>,
    tx: Vec<u64>,
}

impl Metrics {
    /// Adds a `sys` sample taken at `at`; returns the snapshot to show.
    pub fn push(&mut self, raw: RawSys, at: std::time::Instant) -> Snapshot {
        let (prev, elapsed) = match &self.prev {
            Some((p, t)) => (Some(p), at.saturating_duration_since(*t)),
            None => (None, Duration::ZERO),
        };
        let mut snap = snapshot(&raw, prev, elapsed);
        if prev.is_some() {
            let ring = |v: &mut Vec<_>, x| {
                if v.len() == HISTORY {
                    v.remove(0);
                }
                v.push(x);
            };
            let mem = if snap.mem_total == 0 {
                0.0
            } else {
                100.0 * snap.mem_used as f32 / snap.mem_total as f32
            };
            ring(&mut self.cpu, snap.cpu);
            ring(&mut self.mem, mem);
            let ring_u = |v: &mut Vec<u64>, x| {
                if v.len() == HISTORY {
                    v.remove(0);
                }
                v.push(x);
            };
            ring_u(&mut self.rx, snap.net_rx);
            ring_u(&mut self.tx, snap.net_tx);
        }
        snap.cpu_history = self.cpu.clone();
        snap.mem_history = self.mem.clone();
        snap.net_rx_history = self.rx.clone();
        snap.net_tx_history = self.tx.clone();
        self.prev = Some((raw, at));
        snap
    }
}

/// Parses a `ps` reply. The server's core count (in the reply, else `cores`)
/// turns `ps`'s per-core CPU % into a share of the whole machine, as the
/// local monitor shows it.
pub fn processes(body: &str, cores: usize) -> Vec<ProcInfo> {
    let s = sections(body);
    let cores = s
        .get("ncpu")
        .and_then(|l| l.first())
        .and_then(|n| n.trim().parse::<usize>().ok())
        .unwrap_or(cores);
    let mut cwds: HashMap<u32, PathBuf> = HashMap::new();
    for line in s.get("cwd").into_iter().flatten() {
        // `lrwxrwxrwx 1 me me 0 Dec  1 08:00 /proc/1234/cwd -> /home/me/app`
        let Some(at) = line.find("/proc/") else {
            continue;
        };
        let rest = &line[at + 6..];
        let Some((pid, target)) = rest.split_once("/cwd -> ") else {
            continue;
        };
        if let Ok(pid) = pid.parse() {
            cwds.insert(pid, PathBuf::from(target));
        }
    }
    let cores = cores.max(1) as f32;
    let mut out = Vec::new();
    for line in s.get("ps").into_iter().flatten() {
        let mut f = line.split_whitespace();
        let (Some(pid), Some(ppid), Some(cpu), Some(rss), Some(etimes), Some(comm)) =
            (f.next(), f.next(), f.next(), f.next(), f.next(), f.next())
        else {
            continue;
        };
        let Ok(pid) = pid.parse::<u32>() else {
            continue;
        };
        let cmd: Vec<String> = f.map(str::to_owned).collect();
        out.push(ProcInfo {
            pid,
            parent: ppid.parse().ok().filter(|p| *p != 0),
            name: comm.to_owned(),
            exe: None,
            cmd,
            cwd: cwds.remove(&pid),
            cpu: cpu.parse::<f32>().unwrap_or(0.0) / cores,
            memory: rss.parse::<u64>().unwrap_or(0) * 1024,
            run_time: etimes.parse().unwrap_or(0),
        });
    }
    out
}

/// The processes as the monitor/agents panels take them.
pub fn with_processes(mut snap: Snapshot, procs: Vec<ProcInfo>) -> Snapshot {
    snap.processes = Some(Arc::new(procs));
    snap
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cksum_matches_the_posix_tool() {
        // Values from `printf ... | cksum`.
        let sum = |parts: &[&[u8]]| {
            let mut c = Cksum::default();
            for p in parts {
                c.update(p);
            }
            c.to_string()
        };
        assert_eq!(sum(&[]), "4294967295.0");
        assert_eq!(sum(&[b"a"]), "1220704766.1");
        assert_eq!(sum(&[b"hello\n"]), "3015617425.6");
        // Fed in pieces (a growing file) = fed at once.
        assert_eq!(sum(&[b"hel", b"lo", b"\n"]), "3015617425.6");
    }

    #[test]
    fn read_replies() {
        assert_eq!(
            read("300 w\naGk=\n"),
            Some(ReadFile {
                size: 300,
                writable: true,
                bytes: b"hi".to_vec()
            })
        );
        assert_eq!(read("2 -\n").map(|r| r.writable), Some(false));
        assert_eq!(read("cannot read /x\n"), None);
    }

    #[test]
    fn tail_replies() {
        assert_eq!(tail("12\naGk=\n"), Some((12, b"hi".to_vec())));
        assert_eq!(tail("5\n"), Some((5, Vec::new())));
        assert_eq!(tail("5"), Some((5, Vec::new())));
        assert_eq!(tail("cannot read /x\n"), None);
    }

    #[test]
    fn decodes_base64() {
        assert_eq!(base64("aGVsbG8=\n").as_deref(), Some(&b"hello"[..]));
        assert_eq!(base64("AP8=").as_deref(), Some(&b"\x00\xff"[..]));
        assert_eq!(base64("").as_deref(), Some(&b""[..]));
        assert_eq!(base64("not*base64"), None);
        for data in [&b""[..], b"a", b"ab", b"abc", b"\x00\xff\x10hello world"] {
            assert_eq!(base64(&base64_encode(data)).as_deref(), Some(data));
        }
        assert_eq!(base64_encode(b"hello"), "aGVsbG8=");
    }

    #[test]
    fn parses_a_sys_reply() {
        let body = "\
##stat
cpu  100 0 100 800 0 0 0 0 0 0
cpu0 50 0 50 400 0 0 0 0 0 0
cpu1 50 0 50 400 0 0 0 0 0 0
intr 1
##meminfo
MemTotal:        1000 kB
MemAvailable:     250 kB
SwapTotal:        100 kB
SwapFree:         100 kB
##uptime
3600.5 100.0
##netdev
Inter-|   Receive
 face |bytes    packets errs drop fifo frame compressed multicast|bytes
    lo: 999 1 0 0 0 0 0 0 999 1 0 0 0 0 0 0
  eth0: 1000 10 0 0 0 0 0 0 2000 20 0 0 0 0 0 0
##df
Filesystem     1024-blocks    Used Available Capacity Mounted on
/dev/sda1         1000000  400000    600000      40% /
tmpfs                1000       0      1000       0% /run
/dev/sdb1           10000    5000      5000      50% /mnt/My Data
##os
PRETTY_NAME=\"Debian GNU/Linux 12 (bookworm)\"
##host
web1
";
        let a = sys(body).unwrap();
        assert_eq!(a.cpu, (1000, 800));
        assert_eq!(a.cores.len(), 2);
        assert_eq!((a.mem_total, a.mem_available), (1_024_000, 256_000));
        assert_eq!(a.uptime, 3600);
        assert_eq!((a.net_rx, a.net_tx), (1000, 2000));
        let mounts: Vec<&str> = a.disks.iter().map(|d| d.mount.as_str()).collect();
        assert_eq!(mounts, ["/", "/mnt/My Data"]);
        assert_eq!(a.os, "Debian GNU/Linux 12 (bookworm)");
        assert_eq!(a.host, "web1");

        // A second sample: 50% busy, 1000 B/s down.
        let mut b = a.clone();
        b.cpu = (2000, 1300);
        b.net_rx += 1000;
        let snap = snapshot(&b, Some(&a), Duration::from_secs(1));
        assert!((snap.cpu - 50.0).abs() < 0.01, "{}", snap.cpu);
        assert_eq!(snap.net_rx, 1000);
        assert_eq!(snap.mem_used, 1_024_000 - 256_000);
        assert!(sys("##stat\n").is_none());
    }

    #[test]
    fn metrics_keep_history() {
        let mut m = Metrics::default();
        let raw = sys("##stat\ncpu 10 0 10 80 0 0 0 0\n").unwrap();
        let t = std::time::Instant::now();
        assert!(m.push(raw.clone(), t).cpu_history.is_empty());
        let mut next = raw;
        next.cpu = (200, 160);
        let snap = m.push(next, t + Duration::from_secs(2));
        assert_eq!(snap.cpu_history.len(), 1);
    }

    #[test]
    fn parses_processes_and_their_folders() {
        let body = "\
##ncpu
2
##ps
    1     0  0.0  1000 9999 systemd /sbin/init splash
 4242  4000 50.0 20480   60 node node /usr/bin/claude --resume
##cwd
lrwxrwxrwx 1 me me 0 Dec  1 08:00 /proc/4242/cwd -> /home/me/my app
";
        let p = processes(body, 1);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].parent, None);
        let claude = &p[1];
        assert_eq!(claude.name, "node");
        assert_eq!(claude.cmd, ["node", "/usr/bin/claude", "--resume"]);
        assert_eq!(claude.cpu, 25.0);
        assert_eq!(claude.memory, 20480 * 1024);
        assert_eq!(claude.run_time, 60);
        assert_eq!(
            claude.cwd.as_deref(),
            Some(std::path::Path::new("/home/me/my app"))
        );
    }
}
