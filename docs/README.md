# Mao-Term documentation

| Document | Contents |
|---|---|
| [vision.md](vision.md) | What we build, for whom, what it is NOT. |
| [design.md](design.md) | Architecture, crates, threading model, performance budgets. |
| [roadmap.md](roadmap.md) | Milestones and status. |
| [decisions/](decisions/) | ADRs (Architecture Decision Records). |
| [specs/](specs/) | One spec per feature. |
| [releases/](releases/) | Release notes, one file per tag (`v<version>.md`), used by the release workflow. |
| [skills/](skills/) | Skills for coding agents. |

## Specs

| Spec | Milestone | Status |
|---|---|---|
| [terminal-core](specs/terminal-core.md) | M1 | In progress |
| [renderer](specs/renderer.md) | M0–M1 | In progress |
| [workspace-layout](specs/workspace-layout.md) | M2 | In progress |
| [shell-integration](specs/shell-integration.md) | M3 | In progress |
| [input-autocomplete](specs/input-autocomplete.md) | M3 | In progress |
| [file-tree](specs/file-tree.md) | M4 | In progress |
| [document-viewer](specs/document-viewer.md) | M5 | In progress |
| [agents-panel](specs/agents-panel.md) | M6 | In progress |
| [system-monitor](specs/system-monitor.md) | M6 | In progress |
| [config-theming](specs/config-theming.md) | M0–M7 | In progress |
| [mascot](specs/mascot.md) | Pre-M7 | Done (v1) |
| [packaging](specs/packaging.md) | M7 | In progress |
| [ssh-manager](specs/ssh-manager.md) | Pre-M7 | Done |
| [document-editing](specs/document-editing.md) | M5 (follow-up) | Done (v1) |
| [remote-sessions](specs/remote-sessions.md) | Post-M7 | Done (v1) |
| [remote-editing](specs/remote-editing.md) | Post-M7 | Done (v1) |
| [prompt-resize](specs/prompt-resize.md) | Post-M7 | In progress |

## Decisions

| ADR | Title | Status |
|---|---|---|
| [0001](decisions/0001-render-stack.md) | Stack: winit + wgpu + glyphon + alacritty_terminal | Accepted |
| [0002](decisions/0002-native-input-editor.md) | Native input editor for autocomplete | Accepted |
| [0003](decisions/0003-portable-agent-docs.md) | AGENTS.md and skills in docs/, portable across agents | Accepted |
| [0004](decisions/0004-document-viewer.md) | Document viewer: cell grid rendering, syntect, `mao open` over OSC | Accepted |
| [0005](decisions/0005-bottom-input-box.md) | Warp-style input box at the bottom of the pane | Accepted |
| [0006](decisions/0006-app-icon.md) | App icon: pixel-art source, embedded with `embed-resource` | Accepted |
| [0007](decisions/0007-packaging.md) | Installers with `cargo-packager`: NSIS (Windows), .deb + AppImage (Linux) | Accepted |
| [0008](decisions/0008-ssh-config-source-of-truth.md) | SSH hosts live in `~/.ssh/config`, edited as a file | Accepted |
| [0009](decisions/0009-remote-data-channel.md) | Remote panel data over a second system `ssh` running a POSIX script | Accepted |
| [0010](decisions/0010-windows-path.md) | The Windows installer puts Mao-Term on the user's PATH and Explorer's menu (custom NSIS template) | Accepted |
| [0011](decisions/0011-typing-while-a-command-runs.md) | Typing while a command runs goes to the input box and is queued (Unix, bottom mode) | Accepted |
| [0012](decisions/0012-saving-server-files.md) | Saving server files through the panel data channel | Accepted |

Spec statuses: `Draft` → `Approved` → `In progress` → `Done`.
