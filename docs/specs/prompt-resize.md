# Spec: Clean prompt redraw on resize

- **Status:** Done (verified on Windows and Linux)
- **Milestone:** Post-M7 polish
- **Crates:** `mao-terminal`, `shell-integration/`
- **Related:** [shell-integration](shell-integration.md), [terminal-core](terminal-core.md), [workspace-layout](workspace-layout.md), [remote-sessions](remote-sessions.md)

## Goal

Resizing a pane (window, split, sidebar) while zsh sits at its prompt leaves broken copies of
wide prompts (powerlevel10k, right prompts) on screen and in the scrollback; only `Ctrl+L`
cleans the screen, the scrollback stays dirty. After a resize the prompt must look as if it
had been drawn at the new width, with nothing left behind, locally and over SSH.

## Scope

- Resizing settles before the PTY is told (`RESIZE_DEBOUNCE`, 80 ms): the shell gets one
  SIGWINCH per drag, not one per column. *(Done, see below.)*
- While a shell that redraws its whole prompt waits at the prompt, a resize erases that
  prompt first, so the terminal's reflow can't break it and the shell's redraw lands on
  clean rows (what kitty and Ghostty do).
- Our zsh integration announces that it redraws (`OSC 133;A;redraw=1`), locally and on
  servers with the integration installed.

## Out of scope

- bash: readline only redraws the last prompt line; erasing the others would lose them.
  bash keeps today's behavior (reflow).
- PowerShell: it does not redraw the prompt on resize.
- fish: integration is untested; added once fish is validated (see open questions).
- Prompts marked by third parties without `redraw=1` (e.g. p10k's own
  `POWERLEVEL9K_TERM_SHELL_INTEGRATION`): not erased, since we don't know they redraw.
- Programs running in the alternate screen (vim, htop): they repaint themselves.

## Behavior

- Drag a split or the sidebar with zsh + p10k at its prompt: during the drag the prompt
  area may be blank; ~80 ms after releasing, the prompt shows once, at the new width.
  Scrolling up shows no leftovers.
- Text already typed at the prompt is redrawn by zsh too (it is part of its redraw).
- While a command runs (`OSC 133;C` seen) a resize reflows as usual: command output is
  never erased.
- Only the most recent prompt is erased; earlier prompts in the scrollback reflow as text.

## Technical design

- **Debounce (done):** `Terminal::resize` resizes the grid at once and sets `resize_due`;
  `Terminal::flush_resize` sends `Msg::Resize` once due. `mao-app` flushes from
  `about_to_wait` (`resize_tick`) and sleeps with `WaitUntil` only while a resize is pending.
- **Marking the prompt cells** (`mao-terminal/src/prompt_mark.rs`): `alacritty_terminal`'s
  grid has no per-row prompt flag and its I/O thread holds the `Term` lock while parsing,
  so `ScanningPty` can't record a grid position when it sees `OSC 133;A`. Instead it
  rewrites `133;A;redraw=1`, in place and padded to the same length, into an OSC 8
  hyperlink to a private URI (`mao:<n>`, `n` = prompt counter), and rewrites the next
  `133;C` (or a `133;A` without `redraw=1`) into the link's end. Alacritty ignores OSC 133
  anyway (we scan it first), so the stream never grows. Every cell zsh prints while at the
  prompt (prompt, typed text, its own redraws) carries the link, and alacritty keeps it
  through reflow and scrolling. Mao-Term does not render or open OSC 8 links today; when
  it does, `mao:` links are ignored.
- **Erasing on resize:** `Terminal::resize`, while the shell sits at prompt `n` (shared
  `AtomicU32`, 0 = none) and not in the alternate screen, takes the `Term` lock, walks up
  from the cursor row over rows that carry `mao:<n>` or are blank, stops at the first
  other row, and resets the cells from the topmost marked row to the bottom of the screen.
  The cursor is **not** moved: zsh moves up from it by the number of rows it drew, which
  is unchanged because empty rows don't reflow. Then the grid is resized as before.
- **Shell side:** `shell-integration/zsh/.zshrc` emits `\e]133;A;redraw=1\a` (the same
  script is installed on servers). It loads `zsh/zle` first: the module is lazy, and without
  it (a plain `~/.zshrc`, no oh-my-zsh/p10k) `add-zle-hook-widget` fails and the fallback
  marks, without `redraw=1`, were used. Servers with the integration installed before this
  change need *Uninstall* + *Install integration* to get it.
- **Windows:** ConPTY keeps its own copy of the screen, but did not bring the erased prompt
  back in the live test (SSH to zsh + p10k): same code on both OSes.

## Performance

- Idle: no cost (no timer unless a resize is pending).
- Per prompt: two marks rewritten in place; one extra scan for ESC per read, like the
  OSC scanner's. The rewrite only holds back a `ESC ]133;…` cut by the end of a read
  (≤ 64 bytes, until the rest arrives).
- Per resize at a prompt: one walk over the visible rows under the existing `Term` lock.

## Acceptance criteria

- [x] Dragging a split or the sidebar sends one PTY resize, ≤ 100 ms after the drag stops. (`tests/resize.rs`: each step restarts the 80 ms wait; one `Msg::Resize` once due.)
- [x] Linux, local zsh + p10k: resizing at the prompt leaves no broken prompt on screen or in the scrollback. (`tests/linux.rs`, real PTY: a wide two-line prompt, and a real p10k config by hand with `MAO_TEST_ZSHRC`. Dragging sidebar, split and window in the app: checked by hand.)
- [x] Same over SSH to a server with the integration installed. (Linux → local `sshd`, zsh + p10k, script sourced like an install does: `MAO_TEST_COMMAND`.)
- [x] Windows client, SSH to zsh + p10k: same. (Windows 11 → password-only server with p10k, marks added by hand in that session: clean prompt and scrollback after dragging the sidebar; ConPTY did not bring the old prompt back.)
- [x] Resizing while a command prints output never erases that output. (`tests/linux.rs`, zsh and bash.)
- [x] bash and PowerShell prompts behave as before (no erasing). (Windows PowerShell 5.1 live; bash in `tests/linux.rs`.)
- [x] Earlier prompts in the scrollback are never erased. (Unit test on a real `Term`: only the latest prompt id is erased; output and older prompts stay.)

## Open questions

- fish: does it redraw its whole prompt on SIGWINCH in the versions we support?
