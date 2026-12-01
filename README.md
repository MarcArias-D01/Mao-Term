<p align="center">
  <img src="crates/mao-app/assets/icon/mao.png" width="96" alt="Mao-Term icon">
</p>

<h1 align="center">Mao-Term</h1>

<p align="center">
  A fast, modern terminal for Windows and Linux, written in Rust and rendered on the GPU.<br>
  Autocomplete as you type, tabs and splits, and a sidebar with your files, documents, SSH hosts, AI agents and system monitor.
</p>

<p align="center">
  <a href="https://github.com/MarcArias-D01/Mao-Term/releases/latest">Download</a> ·
  <a href="#features">Features</a> ·
  <a href="#keyboard-shortcuts">Shortcuts</a> ·
  <a href="#configuration">Configuration</a> ·
  <a href="docs/README.md">Docs</a>
</p>

---

## Why Mao-Term

- **Fast and light.** GPU rendering (wgpu on Vulkan, DX12 or GL) that only draws when something changes: **0% CPU when idle**. A 108 MB colored log scrolls by as fast as in kitty.
- **Smart input.** A native prompt editor with history suggestions, a completion menu and syntax highlighting, on top of your own PowerShell, bash or zsh. Your dotfiles are not touched.
- **Everything next to the shell.** File tree, document viewer and editor, SSH manager, AI agent sessions and a system monitor in one sidebar that follows the folder you are in, even over SSH.

## Install

Get the package for your system from [Releases](https://github.com/MarcArias-D01/Mao-Term/releases/latest).

| System | Package | How |
|---|---|---|
| Windows 10/11 (x64) | `mao-term_<version>_x64-setup.exe` | Run it. Per-user install, no admin needed. The installer is not code-signed yet, so SmartScreen may warn: *More info → Run anyway*. |
| Debian / Ubuntu 22.04+ | `mao-term_<version>_amd64.deb` | `sudo apt install ./mao-term_<version>_amd64.deb` |
| Any Linux (x86_64) | `mao-term_<version>_x86_64.AppImage` | `chmod +x mao-term_*.AppImage && ./mao-term_*.AppImage` |

`SHA256SUMS` lists the checksum of every package. Linux needs a GPU driver with Vulkan or OpenGL ES (EGL).

<details>
<summary><b>Arch Linux and other distros: build from source</b></summary>

Requirements: Rust 1.90 or newer.

```sh
git clone https://github.com/MarcArias-D01/Mao-Term.git && cd Mao-Term
cargo build --release -p mao-app
install -Dm755 target/release/mao-term ~/.local/bin/mao-term
install -Dm644 crates/mao-app/assets/icon/linux/mao-256.png ~/.local/share/icons/hicolor/256x256/apps/mao-term.png
cat > ~/.local/share/applications/mao-term.desktop <<EOF
[Desktop Entry]
Type=Application
Name=Mao-Term
GenericName=Terminal
Exec=$HOME/.local/bin/mao-term
Icon=mao-term
Terminal=false
Categories=System;TerminalEmulator;
StartupWMClass=mao-term
EOF
```

To update: `git pull`, then run the `cargo build` and the first `install` line again.
</details>

## Features

### Terminal
- Full VT emulation (built on `alacritty_terminal`): 256 colors and truecolor, text styles, wide glyphs and emoji, mouse reporting, bracketed paste, and full-screen apps (htop, vim, btop…).
- **Tabs and split panes**: new ones open in the current folder. Drag dividers to resize, and maximize a pane.
- **Command palette** (`Ctrl+Shift+P`) with fuzzy search over every action.
- **Themes**: 11 built in, among them Tokyo Night, Catppuccin Mocha, Dracula, Nord, Gruvbox, One Dark, Rosé Pine, Solarized and GitHub Light. Pick one with a live preview, or add your own theme files.
- **Glass look**: Acrylic/Mica on Windows 11, translucency on Linux compositors, and a custom title bar.
- **Settings screen** with live controls, saved to `config.toml` without losing your comments.

### Input and autocomplete
- **Shell integration**, injected automatically for PowerShell, bash and zsh. A fish script is included but untested.
- **Warp-style input box** at the bottom of each pane, showing the folder, git branch and last exit code. `inline` mode keeps the classic prompt.
- **Ghost text** from your history, aware of the current folder.
- **Tab menu** with commands, subcommands and flags (git, cargo, npm, docker, winget, ssh…), paths and git branches.
- **History import**: brings in your existing PSReadLine, bash and zsh history.

### Sidebar (left or right)
- **Files**: a tree of the current folder that follows your `cd`. It respects `.gitignore` and works with the keyboard and type-ahead. Drag a file onto the terminal to insert its path. The context menu opens it, cds into it, copies paths and more.
- **Agents**: the AI coding agents running on your machine, grouped by project: Claude Code, Codex, opencode, Gemini CLI, Aider, Cursor Agent, Goose, Amp, Copilot CLI and your own detectors. Each shows the tab it runs in; click to jump there.
- **Monitor**: CPU (total and per core), memory, network and disks with 60-second graphs, and the top processes, which you can sort and kill. It only samples while it is visible.
- **SSH**: your hosts from `~/.ssh/config` and `known_hosts`, with one-click connect. The config opens in the built-in editor.

### Documents
- **Open next to the terminal**: run `mao open <file>`, or click a file in the tree.
- **Markdown** is rendered, with headings, lists, tables and highlighted code, and has a source view.
- **Code, logs, JSON, TOML, YAML…** get syntax highlighting, line numbers and live reload (logs follow the tail).
- **Images** (PNG, JPG, GIF, WebP, BMP, ICO, SVG) with fit, zoom and pan.
- **Editing**: undo/redo and find and replace (`Ctrl+H`). Saving keeps the encoding, line endings and permissions, and you are warned before closing with unsaved changes.

### Remote sessions (SSH)
- **The server's side**: when a pane is connected over SSH, the Files, Monitor and Agents panels show the server's files, performance and agent sessions. They are labelled `⇄ host` so you always know which machine you are looking at.
- **Remote files**: click one to open it.
- **Folder following**: one click installs the shell integration on the server, so the tree follows your `cd` there too. It uninstalls cleanly.
- **One login (Linux)**: the panels reuse the pane's SSH login, so you are not asked for your password twice.

### Maō
A small pixel-art oni who peeks out when a long command finishes (✓/✗, how long it took, exit code). He has opinions about `rm -rf` and `git push --force`. Turn him off in Settings, or call him with `mao oni`.

## Keyboard shortcuts

| Action | Shortcut |
|---|---|
| Command palette | `Ctrl+Shift+P` |
| New tab / close pane | `Ctrl+Shift+T` / `Ctrl+Shift+W` |
| Next / previous tab, go to tab N | `Ctrl+Tab` / `Ctrl+Shift+Tab`, `Alt+1…9` |
| Split right / down | `Ctrl+Shift+D` / `Ctrl+Shift+E` |
| Focus another pane | `Alt+Arrows` |
| Maximize pane | `Ctrl+Shift+Enter` |
| Copy / paste | `Ctrl+Shift+C` (or `Ctrl+C` with a selection) / `Ctrl+Shift+V` |
| Font size | `Ctrl+=` / `Ctrl+-` / `Ctrl+0` |
| Toggle sidebar | `Ctrl+Shift+B` |
| Files / Agents / Monitor / SSH | `Ctrl+Shift+1` / `2` / `3` / `4` |
| Settings | `Ctrl+,` |
| Find / replace in a document | `Ctrl+F` / `Ctrl+H` |
| Word wrap in a document | `Alt+Z` |
| Scroll back | `Shift+PgUp` / `Shift+PgDn`, mouse wheel |

## Configuration

Settings live in `config.toml`. It is created from a commented template the first time you open Settings (`Ctrl+,`):

- Linux: `~/.config/mao-term/config.toml`
- Windows: `%APPDATA%\mao-term\config\config.toml`

```toml
theme = "Tokyo Night"

[sidebar]
position = "right"     # or "left"

[input]
position = "bottom"    # Warp-style box; "inline" keeps the classic prompt

[ssh]
reuse_login = true     # panels share the pane's SSH login (Linux)
```

Every option is explained in the template and in [`docs/specs/config-theming.md`](docs/specs/config-theming.md).

## Platform notes

- **Tested on** Windows 11 and on Arch Linux (Hyprland/Wayland, NVIDIA/Vulkan). X11 and other desktops should work but are not tested yet.
- **Remote panels** need `sh` on the server (Linux, BSD or macOS servers).
- **Not there yet:** search in terminal output, OSC 8 hyperlinks, multi-line input and macOS. See the [roadmap](docs/roadmap.md).

## Development

```sh
cargo run -p mao-app                                   # run (binary: mao-term)
cargo test --workspace                                 # tests
cargo clippy --workspace --all-targets -- -D warnings  # lints
```

Architecture, specs and decisions are in [`docs/`](docs/README.md). Coding agents: read [`AGENTS.md`](AGENTS.md) first.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE))
- MIT License ([LICENSE-MIT](LICENSE-MIT))

at your option.

Unless you explicitly state otherwise, any contribution you intentionally submit for inclusion in Mao-Term, as defined in the Apache-2.0 license, is dual-licensed as above, without any additional terms or conditions.
