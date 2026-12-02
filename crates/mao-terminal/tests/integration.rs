//! End-to-end shell integration: the injected script must report prompt marks,
//! exit codes and the cwd through the real PTY (ConPTY on Windows).

#![cfg(windows)]

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use mao_terminal::{GridSize, Palette, ShellEvent, SpawnOptions, Terminal, TerminalEvent};

const SIZE: GridSize = GridSize {
    cols: 100,
    rows: 30,
    cell_width: 8,
    cell_height: 16,
};

fn wait_for(
    rx: &mpsc::Receiver<TerminalEvent>,
    seen: &mut Vec<ShellEvent>,
    pred: impl Fn(&ShellEvent) -> bool,
) -> bool {
    let deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < deadline {
        if let Ok(TerminalEvent::Shell(e)) = rx.recv_timeout(Duration::from_millis(100)) {
            let hit = pred(&e);
            seen.push(e);
            if hit {
                return true;
            }
        }
    }
    false
}

#[test]
fn powershell_reports_prompt_cwd_and_exit_code() {
    let dir = std::env::temp_dir().join(format!("mao-int-{}", std::process::id()));
    let (tx, rx) = mpsc::channel();
    let term = Terminal::spawn(
        SpawnOptions {
            program: Some("powershell.exe".into()),
            args: vec!["-NoLogo".into(), "-NoProfile".into()],
            working_directory: None,
            scrollback: 100,
            palette: Palette::new([[0; 3]; 16], [255; 3], [0; 3], [128; 3], [64; 3]),
            integration_dir: Some(dir),
        },
        SIZE,
        move |e| {
            let _ = tx.send(e);
        },
    )
    .expect("spawn");

    let mut seen = Vec::new();
    assert!(
        wait_for(&rx, &mut seen, |e| *e == ShellEvent::PromptEnd),
        "no prompt end; events: {seen:?}"
    );
    assert!(seen.contains(&ShellEvent::PromptStart), "events: {seen:?}");

    term.write(b"cd C:\\Windows\r".as_slice());
    assert!(
        wait_for(&rx, &mut seen, |e| *e
            == ShellEvent::Cwd(PathBuf::from(r"C:\Windows"))),
        "no cwd update; events: {seen:?}"
    );

    term.write(b"cmd /c exit 7\r".as_slice());
    assert!(
        wait_for(&rx, &mut seen, |e| *e == ShellEvent::CommandEnd(Some(7))),
        "no exit code; events: {seen:?}"
    );
    term.write(b"exit\r".as_slice());
}

/// PIDs of every live descendant of `root` (children, grandchildren…).
fn descendants(root: u32) -> Vec<u32> {
    let out = std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-Command",
            "Get-CimInstance Win32_Process | ForEach-Object { \"$($_.ProcessId) $($_.ParentProcessId)\" }",
        ])
        .output()
        .expect("list processes");
    let pairs: Vec<(u32, u32)> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let (p, pp) = l.trim().split_once(' ')?;
            Some((p.parse().ok()?, pp.parse().ok()?))
        })
        .collect();
    let mut found = vec![root];
    let mut i = 0;
    while i < found.len() {
        let parent = found[i];
        found.extend(
            pairs
                .iter()
                .filter(|(_, pp)| *pp == parent)
                .map(|(p, _)| *p),
        );
        i += 1;
    }
    found
}

fn alive(pid: u32) -> bool {
    std::process::Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH"])
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains(&pid.to_string()))
}

#[test]
fn closing_the_terminal_kills_the_process_tree() {
    let term = Terminal::spawn(
        SpawnOptions {
            program: Some("powershell.exe".into()),
            args: vec!["-NoLogo".into(), "-NoProfile".into()],
            working_directory: None,
            scrollback: 100,
            palette: Palette::new([[0; 3]; 16], [255; 3], [0; 3], [128; 3], [64; 3]),
            integration_dir: None,
        },
        SIZE,
        |_| {},
    )
    .expect("spawn");
    let shell = term.pid().expect("shell pid");
    // A long-running command with a grandchild, like `npm run dev`.
    term.write(b"cmd /c \"ping -n 600 127.0.0.1 > nul\"\r".as_slice());

    let deadline = Instant::now() + Duration::from_secs(20);
    let tree = loop {
        let tree = descendants(shell);
        // shell + cmd + ping (conhost may show up too).
        if tree.len() >= 3 || Instant::now() > deadline {
            break tree;
        }
        std::thread::sleep(Duration::from_millis(300));
    };
    assert!(tree.len() >= 3, "command did not start: {tree:?}");

    drop(term);
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut left: Vec<u32> = tree.clone();
    while !left.is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(300));
        left.retain(|&pid| alive(pid));
    }
    assert!(
        left.is_empty(),
        "still running after close: {left:?} (tree {tree:?})"
    );
}

#[test]
fn powershell_cwd_with_tricky_paths() {
    // Not `temp_dir()`: it may be an 8.3 short path that PowerShell expands.
    let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("mao-paths-{}", std::process::id()));
    let tricky = base.join("mao dir ñ 日本 #1 %20 [x]");
    std::fs::create_dir_all(&tricky).expect("create dir");
    let (tx, rx) = mpsc::channel();
    let term = Terminal::spawn(
        SpawnOptions {
            program: Some("powershell.exe".into()),
            args: vec!["-NoLogo".into(), "-NoProfile".into()],
            working_directory: None,
            scrollback: 100,
            palette: Palette::new([[0; 3]; 16], [255; 3], [0; 3], [128; 3], [64; 3]),
            integration_dir: Some(base.join("integration")),
        },
        SIZE,
        move |e| {
            let _ = tx.send(e);
        },
    )
    .expect("spawn");
    let mut seen = Vec::new();
    assert!(wait_for(&rx, &mut seen, |e| *e == ShellEvent::PromptEnd));

    // `cd` goes through the PTY as text; -LiteralPath keeps `[x]` literal.
    // Non-ASCII is typed through ConPTY as UTF-16 key events, which is what
    // a user typing it does too.
    let mut targets = vec![tricky.clone(), PathBuf::from(r"\\localhost\C$\Windows")];
    // Optional: a `subst` drive or a real share (MAO_TEST_EXTRA_DIRS=D:\x;\\srv\share).
    if let Ok(extra) = std::env::var("MAO_TEST_EXTRA_DIRS") {
        targets.extend(
            extra
                .split(';')
                .filter(|s| !s.is_empty())
                .map(PathBuf::from),
        );
    }
    for dir in targets {
        let line = format!("Set-Location -LiteralPath '{}'\r", dir.display());
        term.write(line.into_bytes());
        assert!(
            wait_for(&rx, &mut seen, |e| match e {
                ShellEvent::Cwd(p) => p == &dir,
                _ => false,
            }),
            "no cwd {dir:?}; events: {seen:?}"
        );
        // OSC 7 comes from inside `prompt`: wait until the shell reads input
        // again before typing the next line, like a person would.
        assert!(wait_for(&rx, &mut seen, |e| *e == ShellEvent::PromptEnd));
    }
    term.write(b"exit\r".as_slice());
    let _ = std::fs::remove_dir_all(&base);
}
