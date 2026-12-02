# Spec: Terminal core

- **Status:** In progress
- **Milestone:** M1
- **Crates:** `mao-terminal`, `mao-app`
- **Related:** [renderer](renderer.md), [shell-integration](shell-integration.md), [ADR 0001](../decisions/0001-render-stack.md)

## Goal

A correct and fast terminal session: spawn a shell in a PTY, interpret its output (VT/ANSI) and send it keyboard and mouse input. Everything else builds on top of this.

## Scope

- Spawn the configured shell (or the OS default) with initial cwd, env and size.
- Read the PTY on its own thread and feed `alacritty_terminal::Term`.
- Encode keyboard → bytes (modifiers, function keys, app cursor/keypad modes).
- Mouse: report to the program (SGR 1006) when requested; otherwise local selection.
- Bracketed paste. Large pastes without blocking the UI.
- Resize (rows/columns and pixels) → PTY + Term.
- Configurable scrollback (default 10,000 lines).
- Selection (simple, word on double-click, line on triple-click, block with Alt) and copy/paste.
- OSC 8 hyperlinks and URL detection (Ctrl+click to open).
- OSC 52 (copy to clipboard) — can be disabled.
- Window/tab title (OSC 0/2).
- Session end: show exit code and offer close or restart.

## Out of scope

- Command blocks (Future).
- In-terminal image protocols (Sixel, Kitty) — Future.
- Input editor → [input-autocomplete](input-autocomplete.md).

## Behavior

| Action | Default shortcut |
|---|---|
| Copy | `Ctrl+Shift+C` (and copy-on-select, optional) |
| Paste | `Ctrl+Shift+V`, `Shift+Insert`, right click (Windows: copies a selection, else pastes; at the prompt it pastes into the input editor); `Ctrl+V` in the input editor, and on Windows anywhere except full-screen programs (vim keeps its block select) |
| Scroll | wheel, `Shift+PgUp/PgDn` |
| Search buffer | `Ctrl+Shift+F` |
| Font zoom | `Ctrl+=` / `Ctrl+-` / `Ctrl+0` |

## Technical design

```rust
pub struct TerminalSession {
    id: SessionId,
    term: Arc<FairMutex<Term<EventProxy>>>,
    pty_tx: Sender<PtyMsg>,        // input / resize / shutdown to the I/O thread
    child_pid: u32,                // for agents-panel and cwd on Linux
    shell_state: ShellState,       // from shell-integration: prompt / running / unknown
    cwd: Option<PathBuf>,          // from OSC 7
}
```

- One I/O thread per session: reads into 64 KiB buffers, parses under the lock, releases the lock, sends `UserEvent::Wakeup(id)` (coalesced: no new one until the UI consumes it).
- The `Term` lock is never held during I/O or GPU submit: the UI copies what it needs (damaged rows) and releases.
- `Term` events (title, bell, clipboard, exit) → `UserEvent`.
- Default shell: see the platforms table in `design.md`.
- Initial cwd: the focused pane's folder (new tab/split); otherwise the `--cwd <folder>`
  argument (Explorer's *Open in Mao-Term*); otherwise the folder Mao-Term was
  started in, unless that is the program's own folder (Start-menu/taskbar shortcuts start it
  in the install folder), the Windows folder (`Win+R` → System32) or a root: then the home
  folder (`default_cwd` in `mao-app`).
- Clipboard: `arboard` with `wayland-data-control` (Wayland data-control protocol; falls back to
  X11/Xwayland where the compositor lacks it, where native windows may see a stale clipboard).
  Copy and paste both ways checked by hand on Hyprland.

## Performance

- Throughput similar to Alacritty on `cat` of 100 MB.
- No output → the I/O thread is blocked on read (0% CPU).
- The UI never waits on the lock for more than ~1 ms (parser processes bounded chunks).

## Acceptance criteria

- [ ] pwsh, cmd (Windows) and bash, zsh, fish (Linux) start and work.
- [ ] vim/nvim, htop/btop, less, tmux, ssh work without artifacts.
- [ ] Basic `vttest` (cursor, erase, scroll regions) correct.
- [ ] Resizing with a fullscreen program does not corrupt output. *(Linux ✅ nvim, htop, btop: `tests/linux.rs`; less and tmux pending.)*
- [ ] Pasting 1 MB of text does not freeze the window. *(Linux, terminal level ✅: `tests/linux.rs`, nothing lost; in the window and the input editor: pending.)*
- [ ] Closing the tab kills the child process (and its tree on Windows). *(Windows ✅: `tests/integration.rs` closes a terminal running `cmd /c ping …`; the shell, `cmd` and `ping` are gone within seconds. Linux ✅: `tests/linux.rs`, zsh and bash, with a background job and a grandchild.)*

## Open questions

- ~~`alacritty_terminal::tty` or `portable-pty`?~~ → `alacritty_terminal::tty`, validated in M0 (works with ConPTY for input and output).
- Ship Windows Terminal's newer `conpty.dll`/`OpenConsole.exe`? The inbox ConPTY is the throughput bottleneck (see roadmap M1 measurements).
- Copy-on-select enabled by default on Linux?
