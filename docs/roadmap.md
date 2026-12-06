# Roadmap

Status: ⬜ pending · 🟨 in progress · ✅ done

## M0 — Foundations ✅

- ✅ Cargo workspace with the crates from `design.md` (empty), `rust-toolchain.toml`, edition 2024.
- ✅ CI (GitHub Actions): fmt, clippy, test on `windows-latest` and `ubuntu-latest`. `cargo-deny` for licenses. Green on both OSes since 2026-11-20 (github.com/MarcArias-D01/Mao-Term).
- ✅ winit + wgpu window that clears the screen with the theme background color.
- ✅ Minimal config loading (font, size, colors).
- ✅ Spike: validate `alacritty_terminal::tty` with ConPTY on Windows (see ADR 0001). Output and input both work (`crates/mao-terminal/tests/spawn.rs`); `portable-pty` not needed.

**M0 measurements** (release, Windows 11, Intel Iris Xe, empty window):

| Metric | DX12 | Vulkan | GL |
|---|---|---|---|
| Startup to first frame (warm) | ~150 ms | ~125–155 ms | — |
| Idle CPU (10 s) | 0.000% | 0.000% | 0.47% |
| Working set / private | 106 / 100 MB | 113 / 69 MB | 104 / 38 MB |

Cold start (first launch after build) ~300–500 ms due to driver shader caches. Most of the memory is the GPU driver: the RAM budget in `design.md` must be measured relative to this baseline.

## M1 — Minimal usable terminal 🟨

- ✅ Spawn the shell in a PTY, read on its own thread (`alacritty_terminal` event loop; wakeups coalesced).
- ✅ Grid rendering (text + colors + attributes + cursor) with damage tracking (per-row text buffers and quads, only dirty rows reshaped).
- ✅ Keyboard: modifiers, special keys, F1–F12, app cursor mode, AltGr on Windows, injected Unicode. Bracketed paste.
- ✅ Resize, scrollback (wheel, `Shift+PgUp/PgDn`), alternate scroll in full-screen apps, selection (click/drag, double = word, triple = line, Alt = block), copy/paste (`Ctrl+Shift+C/V`, `Ctrl+C` with selection, right click on Windows), zoom (`Ctrl+=/-/0`).
- ✅ Measure performance budgets (see below).
- ✅ Mouse reporting to applications (normal + SGR 1006: clicks, drag/motion, wheel; Shift bypasses it for selection) and focus reporting.
- ⬜ Search in buffer (`Ctrl+Shift+F`), URL detection and OSC 8 hyperlinks.
- ✅ Wide glyphs: text after a wide glyph (emoji, CJK) is anchored to the right column (fixed in M5).
- ⬜ Emoji with variation selectors (`🗂️` is measured 1 cell, drawn 2) and combining characters (dropped today).
- ✅ Shell exit: shows the exit code; Enter restarts the shell, Esc closes the window.
- ✅ Recover from GPU surface loss by recreating the surface (implemented; not exercised yet — hard to trigger on demand).
- 🟨 Verify on Linux: Wayland (Hyprland, Vulkan/NVIDIA) verified 2026-11-30 — rendering, tabs/splits, sidebar, document viewer, blur/transparency. X11 pending.

**M1 measurements** (release, Windows 11, Intel Iris Xe, PowerShell 5.1, 1393×922 window):

| Metric | Result | Budget |
|---|---|---|
| Startup to first frame | ~240 ms (window 21 · GPU/DX12 112 · text pipeline 15–36 · shell spawn 21 · first frame 43) | < 200 ms ❌ |
| Idle CPU (15 s, after shell finished loading) | 0% (no thread ran) | ~0% ✅ |
| `type` of a 19 MB file | 16.1 s — same as native conhost (16.3 s); ConPTY's conhost used 7.8 s CPU vs 4.3 s for Mao-Term | ≈ Alacritty ⚠️ bound by ConPTY |
| Private memory after 10k lines of scrollback filled | ~118 MB | < 50 MB over baseline ✅ |

**M1 measurements on Linux** (release, Arch Linux, Hyprland/Wayland, RTX 3060 Ti/Vulkan, zsh + powerlevel10k, 2026-11-30):

| Metric | Result | Budget |
|---|---|---|
| Startup to shell spawned | 187–265 ms (GPU device 166–247 of it; window 2 · text pipeline 14 · shell spawn ~4) | < 200 ms ⚠️ (GPU init dominates) |
| Idle CPU (after startup settles; 1 pane, and sidebar + doc + split) | 0 ticks in 20 s; main thread wakes ~1×/2 s with the mouse still (kitty: 100–250×/s) | ~0% ✅ |
| Private memory: empty window → 10k lines of scrollback | 78 MB → 97 MB (+19 MB) | < 50 MB over baseline ✅ |
| `cat` of a 108 MB file (1.4M lines with SGR colors) | 1.49 s (PTY reader 1.36 s CPU, main thread 0.5 s); kitty 0.51: 1.46 s; memory flat | ≈ Alacritty ±25% ✅ (vs kitty) |

Also checked on Linux: htop, nvim and btop (alternate screen, colors, Nerd icons), box drawing/blocks, bold/italic/underline/strike, 256/truecolor, emoji, `mao open`, settings screen, system monitor and agents panels. The default font now also matches Nerd Fonts builds (`JetBrainsMono Nerd Font Mono`), the usual install on Linux.

Next steps for startup: create the GPU device in parallel with window creation and shell spawn; cache compiled pipelines. Next step for throughput: evaluate shipping the newer `conpty.dll`/`OpenConsole.exe` from Windows Terminal (as WezTerm does).

## M2 — Multi-terminal 🟨

- ✅ Tabs: create (`Ctrl+Shift+T`, `+`), close (`×`, middle click, `Ctrl+Shift+W` on the last pane), switch (click, `Ctrl+Tab`, `Ctrl+Shift+Tab`, `Alt+1…9`), activity dot for background output.
- ✅ Splits right/down (`Ctrl+Shift+D/E`), drag dividers to resize (PTYs follow), focus with `Alt+Arrows` or click, maximize pane (`Ctrl+Shift+Enter`).
- ✅ Command palette (`Ctrl+Shift+P`) with fuzzy search over every action, keyboard and mouse.
- ✅ Basic status bar: focused pane title, tab/pane position, grid size.
- ✅ Reorder tabs by dragging (confirmed live on Linux).
- ⬜ Rename tabs.
- ✅ New tab/pane inherits the cwd (via shell integration, M3).
- ⬜ Restore tabs/splits on restart (optional).

## M3 — Shell integration + autocomplete 🟨

- ✅ OSC 133/7 scanner in front of the parser (`ScanningPty`); ConPTY passes the sequences through (end-to-end test).
- ✅ Automatic injection without touching dotfiles. PowerShell 5.1/7 validated on Windows; bash and zsh validated on Linux (A/B/C/D, exit codes, OSC 7); fish written but **untested**.
- ✅ Native prompt editor drawn over the grid where the prompt ends: word/selection editing, undo, emacs keys, syntax highlighting, history Up/Down filtered by prefix.
- ✅ Ghost text from history (cwd-aware), accept with →/End (Ctrl+→ one word); imports PSReadLine/bash/zsh history.
- ✅ Tab completion menu: commands (specs, history, `PATH`), subcommands and options (git, cargo, npm, docker, winget, cd…), paths (quoted per shell), git branches read from `.git`.
- ✅ Status bar shows cwd and the last non-zero exit code; tabs are named after their folder.
- ✅ Grid text pinned to cells (fixes a drift of ~0.4 px/column present since M1; cosmic-text's `monospace_width` snapping is broken).
- ⬜ Multi-line input (Shift+Enter), `Ctrl+R` history search, click to move the caret.
- ⬜ Completion on a worker thread (today: synchronous local reads; network paths are skipped).
- ⬜ Shell aliases/functions as completion candidates; importer for Fig specs.
- 🟨 Verify bash/zsh/fish on Linux: bash and zsh ✅ (fixed: bash never sent `133;C` → now via `PS0`; zsh lost the prompt marks after the first command with powerlevel10k → now emitted from precmd + `zle-line-init`). fish ⬜.

## M4 — Sidebar + file tree 🟨

- ✅ Panel buttons (Files, Agents, Monitor, Settings; Segoe Fluent/MDL2 icons on Windows, Nerd Fonts Codicons when a Nerd Font is installed (Linux), plain symbols otherwise) — since the pre-M7 polish, small rounded buttons in the full-width tab bar instead of a left activity bar — and collapsible, resizable sidebar (`Ctrl+Shift+B`, `Ctrl+Shift+1/2/3`).
- ✅ `mao-fs`: listing on a worker thread, `.gitignore`-aware (toggle from the palette), natural sort, watchers only on visible folders with debounced re-listing. Closed sidebar = no threads, no watchers (measured: idle CPU 0%, +2 threads only while open).
- ✅ Tree follows the focused pane's cwd; lazy expansion, keyboard navigation (arrows, Enter, `Ctrl+Enter` = cd/insert path, type-ahead), mouse wheel, scrollbar.
- ✅ Actions: click previews a file in the document viewer, double click opens it (folders: `cd`), drag onto a terminal inserts the path (relative to the shell's folder when possible), context menu (open, open with default app, cd here, open in new tab, insert/copy path, copy relative path, reveal in file explorer).
- ✅ Settings button / `Ctrl+,` opens the config file (created from a commented template).
- ✅ UI top layer so menus and popups cover the text below them.
- ⬜ Per-file git status, file-type icons, "pin root" / repo-root option, filter-as-you-type (today: type-ahead jump), persist sidebar width.
- ✅ Open files in the document viewer (M5).

## M5 — Document viewer 🟨

- ✅ `mao-docs`: background loader + watcher (auto-reload, log tail), type detection, binary detection, UTF-16, 64 MB cap.
- ✅ Document pane in the split tree (reused per tab), header with kind/size/lines and Source/Wrap/Fit/Open buttons, title and status bar info.
- ✅ Markdown rendered on the cell grid (headings, emphasis, lists, task lists, quotes, box-drawn tables, highlighted code blocks) + source view ([ADR 0004](decisions/0004-document-viewer.md)).
- ✅ Code/text/JSON/TOML/YAML/logs highlighted with syntect + bat grammars; line numbers; wrap toggle; plain text first, highlighting after (first screen ~2 ms; 10 MB log in 128 ms).
- ✅ Images (png/jpg/gif/webp/bmp/ico) and SVG (resvg) on a new mipmapped textured-quad pipeline: fit, zoom, pan.
- ✅ Search (`Ctrl+F`, all matches highlighted), mouse selection, copy, keyboard scrolling.
- ✅ `mao open <file>` in pwsh/bash/zsh/fish via OSC 7770 (ConPTY passes it through); opens from the file tree (click = preview).
- ✅ Idle CPU 0% with documents open; grammars (~50 MB) freed when the last document closes.
- ✅ Editing text documents after a click ([document-editing](specs/document-editing.md)): undo/redo, indent, line moves, atomic save keeping encoding/line endings/permissions, conflict warning, close/quit guards; ~0.1 ms per keystroke in a 9 MB file.
- ✅ Find & replace (`Ctrl+H`).
- ⬜ Palette `Open File…` / quick open, Ctrl+click on paths in terminal output.
- ⬜ Huge files (> 64 MB) by chunks/mmap; lazy highlighting of the visible part only.
- ⬜ Inline images in Markdown, clickable links, JSON folding, animated GIFs.

## M6 — Agents + monitor 🟨

- ✅ `mao-sysmon`: sampler thread on `sysinfo`, only while a panel needs it (0% CPU otherwise), 60 s history, kill.
- ✅ `mao-agents`: configurable detectors (Claude Code, opencode, Codex, Gemini CLI, Aider, Cursor Agent, Goose, Amp, Copilot CLI + `[[agents.detector]]`), root-process dedupe, child processes folded into the session, desktop/editor look-alikes excluded.
- ✅ Agents panel: grouped by project, pid · uptime · CPU · memory, "tab N" when running in a Mao-Term pane (shell pid ancestry); click = go to pane / open a tab in its folder; context menu (go to pane, open in new tab, reveal, copy path/PID, sessions folder, kill with confirmation); badge on the Agents button.
- ✅ Monitor panel: CPU graph + per-core bars, memory graph, page file, network graph, disks, uptime/OS, top processes sortable by CPU/memory with kill.
- ✅ Status bar: agents count, CPU and RAM while a sampling panel is open.
- 🟨 Config hot reload: every window follows `config.toml` live ([spec](specs/config-theming.md)); ⬜ new detectors without restart; background counter mode.
- ⬜ Sampling cost < 1% of a core (measured ~1.7% total with the monitor open).
- ⬜ Battery, temperatures, disk I/O, per-interface network, alert thresholds; verify on Linux.

## Pre-M7 polish ✅

- ✅ Themes: 11 built-in + user theme files, `theme = "…"` + `[colors]` overrides, live picker with preview (palette → *Select Theme…*).
- ✅ Warp-style input box at the bottom of each pane (context line with folder, git branch and exit code; output above; live prompt hidden) — [ADR 0005](decisions/0005-bottom-input-box.md). `[input] position = "inline"` keeps the old overlay.
- ✅ In-app settings screen with live controls, saved to `config.toml` keeping comments.
- ✅ Your own theme: *New from current* (Settings / palette) writes `themes/<name>.toml` from the colors on screen, activates it and opens it for editing; each save applies live ([spec](specs/config-theming.md)).
- ✅ Glass look on Windows 11 (translucent background + Acrylic/Mica backdrop) and custom title bar (no OS caption; window buttons in the tab bar). Idle CPU still 0%.
- ✅ Panel buttons moved from the left activity bar to the right end of the tab bar as small rounded buttons (renderer: rounded, antialiased UI rects).
- ✅ Document header: *Preview \| Source* segmented control, *Wrap* toggle, *Default app ↗*, close button.
- ✅ Maō, the mascot ([spec](specs/mascot.md)): peeks out when a command of ≥ 10 s finishes (✓/✗, duration, exit code, tab), quips for `rm -rf`/`git push --force`/`sudo`, *Summon Maō* in the palette; Settings toggle; `mao oni [--ascii] [message]` prints him in the terminal, with a speech bubble. Timer only while he is out (idle CPU 0%).
- ✅ App icon ([ADR 0006](decisions/0006-app-icon.md)): grey pixel-art terminal tile with Maō's horns and `>_`; in the exe, title bar, taskbar and Alt+Tab.
- ✅ Sidebar runs the full window height; the tab bar starts at its right edge.
- ✅ Sidebar on the right as an option (`[sidebar] position`, Settings); fixed resizing by drag (it jumped back since the full-height layout).
- ✅ SSH manager ([ssh-manager](specs/ssh-manager.md)): hosts from `~/.ssh/config` + known_hosts, completion for ssh/scp/sftp/rsync, SSH panel (`Ctrl+Shift+4`), *Connect to SSH Host…*. Verified on Windows and Linux.
- ✅ Remote sessions ([remote-sessions](specs/remote-sessions.md)): server files, monitor and agents over a second `ssh` (shared login on Linux), one-click shell integration on the server; server files shown in a document pane follow appends (logs) and can be edited and saved back ([remote-editing](specs/remote-editing.md): safe replace, conflict check). Verified on a Windows client (key auth and the password-only message); editing server files also confirmed live from a Linux client.
- ✅ Clean prompt redraw on resize ([prompt-resize](specs/prompt-resize.md)): one PTY resize per drag; zsh prompts (p10k) erased before reflow so no broken copies stay on screen or in the scrollback. Verified on Windows over SSH and on Linux (PTY tests local and over SSH, plus dragging in the window).
- ✅ Wayland clipboard (data-control) and pasting several lines into the input box.
- 🟨 Typing while a command runs goes to the bottom box and is queued ([ADR 0011](decisions/0011-typing-while-a-command-runs.md), Unix). Queue and `sudo` password confirmed live; Python REPL pending.
- ✅ Glass: `backdrop = "none"` shows the desktop sharp (no blur), `tint` keeps the theme color over the desktop, no ghost of the native caption.
- ✅ Panics are written to `<data dir>/crash.log` (release builds have no console).
- ⬜ Command blocks (group output per command, collapse, copy, jump between commands).
- ⬜ Click in the input box to move the caret; multi-line input.

## M7 — Polish and distribution ⬜

- ⬜ Settings editor (themes already done).
- 🟨 Packages ([spec](specs/packaging.md), [ADR 0007](decisions/0007-packaging.md)): `cargo-packager` config, NSIS setup `.exe` (Windows, per-user), `.deb` + AppImage (Linux), taskbar/launcher identity, release workflow on `v*` tags. ⬜ winget manifest, code signing.
- ⬜ User documentation.

## Future (unscheduled)

- Command blocks (output grouped per command, Warp-style).
- AI suggestions (natural language → command, explain errors).
- PDF viewer, light document editing.
- Detailed agent session status (reading their logs/transcripts).
- GPU in the system monitor.
- macOS.
- Plugins.
