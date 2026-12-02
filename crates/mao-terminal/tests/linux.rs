//! End-to-end checks on a real Unix PTY with real shells and programs. A test
//! whose program is not installed is skipped (it says so on stderr).

#![cfg(target_os = "linux")]
#![allow(clippy::print_stderr)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use mao_terminal::{
    GridSize, Palette, RenderOptions, ShellEvent, SpawnOptions, Terminal, TerminalEvent,
};

const TIMEOUT: Duration = Duration::from_secs(20);

fn size(cols: u16, rows: u16) -> GridSize {
    GridSize {
        cols,
        rows,
        cell_width: 8,
        cell_height: 16,
    }
}

fn installed(program: &str) -> bool {
    let found = std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(program).is_file()));
    if !found {
        eprintln!("SKIPPED: {program} is not installed");
    }
    found
}

fn scratch(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

struct Session {
    term: Terminal,
    rx: mpsc::Receiver<TerminalEvent>,
    seen: Vec<ShellEvent>,
}

impl Session {
    fn spawn(program: &str, args: &[&str], integration: Option<PathBuf>, size: GridSize) -> Self {
        let (tx, rx) = mpsc::channel();
        let term = Terminal::spawn(
            SpawnOptions {
                program: Some(program.into()),
                args: args.iter().map(|&a| a.to_owned()).collect(),
                working_directory: None,
                scrollback: 5000,
                palette: Palette::new([[0; 3]; 16], [255; 3], [0; 3], [128; 3], [64; 3]),
                integration_dir: integration,
            },
            size,
            move |e| {
                let _ = tx.send(e);
            },
        )
        .expect("spawn");
        Self {
            term,
            rx,
            seen: Vec::new(),
        }
    }

    /// zsh with our integration. The user's config is replaced by `rc`, and
    /// the history is never written.
    fn zsh(name: &str, rc: &str, size: GridSize) -> Self {
        let dir = scratch(name);
        std::fs::write(dir.join(".zshrc"), format!("{rc}\nunset HISTFILE\n")).expect("zshrc");
        // Named `zsh` so it is detected as such.
        let zsh = script(
            &dir,
            "zsh",
            &format!(
                "export MAO_USER_ZDOTDIR='{}'\nexec /usr/bin/env zsh \"$@\"",
                dir.display()
            ),
        );
        let mut s = Self::spawn(&zsh, &[], Some(dir.join("integration")), size);
        s.prompt();
        s
    }

    fn bash(name: &str, rc: &str, size: GridSize) -> Self {
        let dir = scratch(name);
        std::fs::write(dir.join(".bashrc"), format!("{rc}\nunset HISTFILE\n")).expect("bashrc");
        let bash = script(
            &dir,
            "bash",
            &format!(
                "export HOME='{}'\nexec /usr/bin/env bash \"$@\"",
                dir.display()
            ),
        );
        let mut s = Self::spawn(&bash, &[], Some(dir.join("integration")), size);
        s.prompt();
        s
    }

    fn wait(&mut self, pred: impl Fn(&ShellEvent) -> bool) {
        let deadline = Instant::now() + TIMEOUT;
        while Instant::now() < deadline {
            if let Ok(TerminalEvent::Shell(e)) = self.rx.recv_timeout(Duration::from_millis(50)) {
                let hit = pred(&e);
                self.seen.push(e);
                if hit {
                    self.settle();
                    return;
                }
            }
        }
        let text = self.dump();
        panic!("shell event not seen; got {:?}; screen:\n{text}", self.seen);
    }

    fn prompt(&mut self) {
        self.wait(|e| *e == ShellEvent::PromptEnd);
    }

    fn run(&mut self, line: &str) {
        self.term.write(format!("{line}\r").into_bytes());
        self.prompt();
    }

    /// Waits until the screen stops changing.
    fn settle(&mut self) {
        let mut last = self.screen();
        let mut quiet = 0;
        let deadline = Instant::now() + TIMEOUT;
        while quiet < 6 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
            let now = self.screen();
            quiet = if now == last { quiet + 1 } else { 0 };
            last = now;
        }
    }

    fn wait_text(&mut self, text: &str) {
        let deadline = Instant::now() + TIMEOUT;
        while Instant::now() < deadline {
            if self.dump().contains(text) {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("{text:?} never shown; screen:\n{}", self.dump());
    }

    /// Like a drag: one step per column, then the PTY is told once.
    fn drag(&mut self, to: GridSize) {
        while self.term.size().cols != to.cols {
            let from = self.term.size().cols;
            let cols = if from < to.cols { from + 1 } else { from - 1 };
            self.term.resize(size(cols, to.rows));
        }
        self.term.resize(to);
        self.apply();
    }

    fn apply(&mut self) {
        if let Some(due) = self.term.resize_due() {
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
            self.term.flush_resize(Instant::now());
        }
        std::thread::sleep(Duration::from_millis(150));
        self.settle();
    }

    fn rows(&mut self) -> (Vec<String>, usize) {
        let mut rows = vec![String::new(); usize::from(self.term.size().rows)];
        let info = self.term.render(
            RenderOptions {
                focused: true,
                force_full: true,
                hide_cursor: true,
            },
            |i, cells| {
                let line: String = cells
                    .iter()
                    .filter(|c| !c.style.spacer)
                    .map(|c| c.ch)
                    .collect();
                rows[i] = line.trim_end().to_owned();
            },
        );
        (rows, info.display_offset)
    }

    fn screen(&mut self) -> Vec<String> {
        self.rows().0
    }

    /// Scrollback and screen, without trailing blank rows.
    fn dump(&mut self) -> String {
        self.term.scroll_lines(1_000_000);
        let mut out = Vec::new();
        loop {
            let (rows, offset) = self.rows();
            if offset == 0 {
                out.extend(rows);
                break;
            }
            out.push(rows[0].clone());
            self.term.scroll_lines(-1);
        }
        out.join("\n").trim_end().to_owned()
    }
}

fn script(dir: &Path, name: &str, body: &str) -> String {
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("script");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    path.display().to_string()
}

/// Two-line prompt filling the width, with a right prompt: what breaks on reflow.
const WIDE_PROMPT: &str = r#"
setopt prompt_subst
PROMPT='TOP${(l:COLUMNS-6::-:)}END'$'\n''INPUT> '
RPROMPT='RIGHTSIDE'
"#;

fn count(text: &str, needle: &str) -> usize {
    text.matches(needle).count()
}

#[test]
fn zsh_prompt_is_clean_after_resizing() {
    if !installed("zsh") {
        return;
    }
    let mut s = Session::zsh("zsh-resize", WIDE_PROMPT, size(100, 24));
    s.run("echo one");
    s.term.write(&b"typed text"[..]);
    s.settle();
    let before = s.dump();
    // Older prompts reflow as text: only the last one must stay whole.
    for cols in [60, 35, 120, 50, 100] {
        s.drag(size(cols, 24));
        let text = s.dump();
        let last = text.rfind("TOP").expect("prompt");
        assert_eq!(
            count(&text, "TOP"),
            count(&before, "TOP"),
            "{cols}:\n{text}"
        );
        assert_eq!(count(&text, "typed text"), 1, "{cols}:\n{text}");
        assert!(text[..last].contains("\none\n"), "output lost:\n{text}");
        let tail: Vec<&str> = text[last..].lines().collect();
        assert_eq!(tail.len(), 2, "{cols}:\n{text}");
        assert!(tail[0].ends_with("END"), "{cols}:\n{text}");
        assert!(tail[1].starts_with("INPUT> typed text"), "{cols}:\n{text}");
    }
}

#[test]
fn zsh_prompt_is_clean_at_the_bottom_of_the_screen() {
    if !installed("zsh") {
        return;
    }
    let mut s = Session::zsh("zsh-bottom", WIDE_PROMPT, size(100, 24));
    s.run("seq 1 60 | sed 's/^/line-/'");
    let before = s.dump();
    for (cols, rows) in [(60, 24), (100, 24), (40, 12), (110, 30), (100, 24)] {
        s.drag(size(cols, rows));
        let text = s.dump();
        assert_eq!(
            count(&text, "TOP"),
            count(&before, "TOP"),
            "{cols}x{rows}:\n{text}"
        );
        for i in 1..=60 {
            let line = format!("line-{i}");
            assert_eq!(
                text.lines().filter(|l| **l == *line).count(),
                1,
                "{line} at {cols}x{rows}:\n{text}"
            );
        }
        let last = text.rfind("TOP").expect("prompt");
        assert_eq!(text[last..].lines().count(), 2, "{cols}x{rows}:\n{text}");
    }
}

/// The user's real setup, by hand: `MAO_TEST_ZSHRC=~/.zshrc`, or
/// `MAO_TEST_COMMAND=<program>` (e.g. a script that runs `ssh`), plus
/// `MAO_TEST_MARK=<text that starts a line only in the prompt>`.
#[test]
fn own_zsh_config_is_clean_after_resizing() {
    let start = size(110, 24);
    let mut s = if let Ok(command) = std::env::var("MAO_TEST_COMMAND") {
        let mut s = Session::spawn(&command, &[], None, start);
        s.prompt();
        s
    } else if let Ok(rc) = std::env::var("MAO_TEST_ZSHRC") {
        Session::zsh("zsh-own", &format!("source {rc}"), start)
    } else {
        eprintln!("SKIPPED: MAO_TEST_ZSHRC / MAO_TEST_COMMAND not set");
        return;
    };
    let mark = std::env::var("MAO_TEST_MARK").expect("MAO_TEST_MARK");
    // A leading space and no history file: nothing is recorded.
    s.run(" unset HISTFILE; clear");
    s.run(" seq 1 40 | sed 's/^/line-/'");
    s.term.write(&b"typed text"[..]);
    s.settle();
    let marks = |t: &str| t.lines().filter(|l| l.starts_with(&mark)).count();
    let before = marks(&s.dump());
    assert!(before >= 2, "mark not in the prompt:\n{}", s.dump());
    for cols in [70, 45, 130, 60, 110] {
        s.drag(size(cols, 24));
        let text = s.dump();
        let tail = text.find("line-40").expect("output");
        eprintln!("=== {cols}\n{}", &text[tail..]);
        assert_eq!(marks(&text), before, "{cols}:\n{text}");
        assert_eq!(count(&text, "typed text"), 1, "{cols}:\n{text}");
        for i in 1..=40 {
            let line = format!("line-{i}");
            assert_eq!(text.lines().filter(|l| **l == *line).count(), 1, "{line}");
        }
    }
}

fn resize_during_output(s: &mut Session) {
    s.term
        .write(&b"for i in $(seq 1 40); do echo out-$i; sleep 0.05; done\r"[..]);
    s.wait_text("out-5");
    for cols in [70, 50, 90, 60, 100] {
        for c in [cols + 2, cols + 1, cols] {
            s.term.resize(size(c, 24));
        }
        std::thread::sleep(Duration::from_millis(120));
        s.term.flush_resize(Instant::now());
        std::thread::sleep(Duration::from_millis(100));
    }
    s.prompt();
    let text = s.dump();
    for i in 1..=40 {
        let line = format!("out-{i}");
        assert_eq!(
            text.lines().filter(|l| **l == *line).count(),
            1,
            "{line}:\n{text}"
        );
    }
}

#[test]
fn resizing_while_a_command_prints_keeps_its_output() {
    if installed("zsh") {
        resize_during_output(&mut Session::zsh("zsh-out", WIDE_PROMPT, size(100, 24)));
    }
    resize_during_output(&mut Session::bash("bash-out", "PS1='$ '", size(100, 24)));
}

#[test]
fn bash_prompt_is_not_erased() {
    let mut s = Session::bash("bash-resize", r"PS1='FIRSTLINE\nINPUT> '", size(100, 24));
    s.run("echo one");
    for cols in [60, 30, 100] {
        s.drag(size(cols, 24));
        let text = s.dump();
        assert_eq!(count(&text, "FIRSTLINE"), 2, "{cols}:\n{text}");
        assert!(text.contains("\none\n"), "{cols}:\n{text}");
    }
}

fn shell_states(s: &mut Session) {
    let dir = scratch(&format!("cwd-{:?}", s.term.shell_kind()));
    let tricky = dir.join("mao dir ñ 日本 #1 %20 [x]");
    std::fs::create_dir_all(&tricky).expect("dir");

    s.term
        .write(format!("pushd '{}'\r", tricky.display()).into_bytes());
    s.wait(|e| *e == ShellEvent::Cwd(tricky.clone()));
    s.prompt();
    s.term.write(&b"(exit 7)\r"[..]);
    s.wait(|e| *e == ShellEvent::CommandEnd(Some(7)));
    s.prompt();

    // Ctrl+C: kills the running command and comes back to the prompt.
    s.seen.clear();
    s.term.write(&b"sleep 60\r"[..]);
    s.wait(|e| *e == ShellEvent::CommandStart);
    s.term.write(&b"\x03"[..]);
    s.wait(|e| *e == ShellEvent::CommandEnd(Some(130)));
    s.prompt();
    // Ctrl+C at the prompt: a fresh prompt.
    s.term.write(&b"half typed\x03"[..]);
    s.prompt();
    s.run("echo still-alive");
    assert!(s.dump().lines().any(|l| l == "still-alive"));
}

#[test]
fn zsh_and_bash_report_states_and_cwd() {
    if installed("zsh") {
        shell_states(&mut Session::zsh("zsh-st", "PROMPT='> '", size(100, 24)));
    }
    shell_states(&mut Session::bash("bash-st", "PS1='> '", size(100, 24)));
}

#[test]
fn without_integration_shells_are_classic() {
    for shell in ["zsh", "bash"] {
        if !installed(shell) {
            continue;
        }
        let args: &[&str] = if shell == "zsh" {
            &["-f"]
        } else {
            &["--norc", "--noprofile"]
        };
        let mut s = Session::spawn(shell, args, None, size(80, 24));
        s.settle();
        s.term.write(&b" HISTFILE=; echo a$((1+1))b\r"[..]);
        s.wait_text("a2b");
        s.drag(size(50, 24));
        s.term.write(&b"echo c$((1+2))d\r"[..]);
        s.wait_text("c3d");
        while let Ok(e) = s.rx.try_recv() {
            assert!(!matches!(
                e,
                TerminalEvent::Shell(ShellEvent::PromptStart | ShellEvent::PromptEnd)
            ));
        }
    }
}

fn alive(pid: &str) -> bool {
    // A zombie is dead, just not reaped yet.
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .is_ok_and(|s| !s.rsplit(')').next().unwrap_or("").starts_with(" Z"))
}

#[test]
fn closing_the_terminal_kills_its_processes() {
    for zsh in [true, false] {
        if zsh && !installed("zsh") {
            continue;
        }
        let dir = scratch(if zsh { "kill-zsh" } else { "kill-bash" });
        let mut s = if zsh {
            Session::zsh("zsh-kill", "PROMPT='> '", size(100, 24))
        } else {
            Session::bash("bash-kill", "PS1='> '", size(100, 24))
        };
        // A job in the background, and a child with a grandchild in front.
        let pids = dir.join("pids");
        s.run(&format!("sleep 600 & echo $! >> '{}'", pids.display()));
        s.term.write(
            format!(
                "sh -c 'sleep 600 & echo $! >> \"{0}\"; echo $$ >> \"{0}\"; wait'\r",
                pids.display()
            )
            .into_bytes(),
        );
        let deadline = Instant::now() + TIMEOUT;
        let mut list: Vec<String>;
        loop {
            list = std::fs::read_to_string(&pids)
                .unwrap_or_default()
                .lines()
                .map(str::to_owned)
                .collect();
            if list.len() == 3 || Instant::now() > deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(list.len(), 3, "commands did not start");
        list.push(s.term.pid().expect("pid").to_string());
        assert!(list.iter().all(|p| alive(p)));

        drop(s);
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut left = list.clone();
        while !left.is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
            left.retain(|p| alive(p));
        }
        // Don't leave them behind if the check fails.
        for pid in &left {
            let _ = std::process::Command::new("kill").arg(pid).status();
        }
        assert!(
            left.is_empty(),
            "zsh={zsh}: still running {left:?} of {list:?}"
        );
    }
}

#[test]
fn pasting_a_megabyte_does_not_block() {
    let dir = scratch("paste");
    let out = dir.join("out");
    let mut s = Session::bash("bash-paste", "PS1='> '", size(100, 24));
    s.term
        .write(format!("cat > '{}'\r", out.display()).into_bytes());
    s.wait(|e| *e == ShellEvent::CommandStart);
    s.settle();
    let line = "0123456789abcdef".repeat(4)[..63].to_owned() + "\n";
    let text = line.repeat(1024 * 1024 / line.len());
    let start = Instant::now();
    s.term.paste(&text);
    let took = start.elapsed();
    // The UI keeps drawing meanwhile.
    let mut slowest = Duration::ZERO;
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let t = Instant::now();
        s.screen();
        slowest = slowest.max(t.elapsed());
        let len = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0);
        if len >= text.len() as u64 || Instant::now() > deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(16));
    }
    eprintln!(
        "paste() {took:?}, all in {:?}, slowest render {slowest:?}",
        start.elapsed()
    );
    assert!(took < Duration::from_millis(100), "paste took {took:?}");
    assert!(
        std::fs::read_to_string(&out).expect("out") == text,
        "data lost"
    );
}

/// What the input editor does with several lines: one paste, then Enter.
#[test]
fn several_lines_are_one_submission() {
    let check = |mut s: Session| {
        assert!(s.term.modes().bracketed_paste);
        s.seen.clear();
        s.term.paste("echo first-$((1+1))\necho second-$((1+2))");
        s.term.write(&b"\r"[..]);
        s.prompt();
        let text = s.dump();
        for line in ["first-2", "second-3"] {
            assert_eq!(text.lines().filter(|l| *l == line).count(), 1, "{text}");
        }
        // (bash sends one `CommandStart` per line, from PS0.)
        for once in [ShellEvent::CommandEnd(Some(0)), ShellEvent::PromptEnd] {
            let n = s.seen.iter().filter(|e| **e == once).count();
            assert_eq!(n, 1, "{once:?}: {:?}", s.seen);
        }
    };
    if installed("zsh") {
        check(Session::zsh("zsh-lines", "PROMPT='> '", size(100, 24)));
    }
    check(Session::bash("bash-lines", "PS1='> '", size(100, 24)));
}

/// After resizing a full-screen program the screen must be the one a fresh
/// start at that size draws.
fn fullscreen_resize(program: &str, args: &[&str], quit: &'static [u8]) {
    if !installed(program) {
        return;
    }
    let mut fresh = Session::spawn(program, args, None, size(90, 25));
    std::thread::sleep(Duration::from_secs(1));
    fresh.settle();
    let mut want = fresh.screen();
    fresh.term.write(quit);

    let mut s = Session::spawn(program, args, None, size(120, 35));
    std::thread::sleep(Duration::from_secs(1));
    s.settle();
    for to in [size(60, 15), size(140, 40), size(90, 25)] {
        s.drag(to);
    }
    let mut got = s.screen();
    s.term.write(quit);
    if program == "less" {
        // Its prompt names the file only until the first repaint (then `:`).
        want.pop();
        got.pop();
    }
    assert!(
        want.iter().any(|l| !l.is_empty()),
        "{program}: empty screen"
    );
    assert_eq!(got, want, "{program}");
}

#[test]
fn nvim_survives_resizing() {
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/src/pty.rs");
    fullscreen_resize("nvim", &["--clean", "-n", file], b":q!\r");
}

#[test]
fn less_survives_resizing() {
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/src/pty.rs");
    fullscreen_resize("less", &[file], b"q");
}

#[test]
fn monitors_survive_resizing() {
    // Their numbers change: check the frame instead.
    for (program, needles) in [("htop", ["PID", "F10Quit"]), ("btop", ["cpu", "proc"])] {
        if !installed(program) {
            continue;
        }
        let mut s = Session::spawn(program, &[], None, size(120, 35));
        std::thread::sleep(Duration::from_secs(1));
        // Never quiet (they refresh all the time): no `drag`, which settles.
        for to in [size(90, 26), size(140, 40), size(100, 30)] {
            s.term.resize(to);
            std::thread::sleep(Duration::from_millis(120));
            s.term.flush_resize(Instant::now());
            std::thread::sleep(Duration::from_millis(300));
        }
        std::thread::sleep(Duration::from_secs(2));
        let screen = s.screen().join("\n");
        eprintln!("{screen}");
        for n in needles {
            assert_eq!(count(&screen, n).min(1), 1, "{program} {n}:\n{screen}");
        }
        assert!(s.term.modes().alt_screen);
        s.term.write(&b"q"[..]);
    }
}

#[test]
fn line_mode_tells_who_reads_the_keys() {
    let mut s = Session::bash("bash-mode", "PS1='> '", size(100, 24));
    assert!(!s.term.line_mode(), "readline reads keys itself");
    s.term.write(&b"sleep 2\r"[..]);
    s.wait(|e| *e == ShellEvent::CommandStart);
    assert!(s.term.line_mode(), "plain command");
    s.prompt();
    s.term.write(&b"read -rs x\r"[..]);
    s.wait(|e| *e == ShellEvent::CommandStart);
    assert!(!s.term.line_mode(), "hidden input, like a password");
    s.term.write(&b"secret\r"[..]);
    s.prompt();
    if installed("zsh") {
        let mut s = Session::zsh("zsh-mode", "PROMPT='> '", size(100, 24));
        assert!(!s.term.line_mode(), "zle reads keys itself");
        s.term.write(&b"sleep 2\r"[..]);
        s.wait(|e| *e == ShellEvent::CommandStart);
        assert!(s.term.line_mode(), "plain command");
    }
}
