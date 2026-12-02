# Spec: Shell integration

- **Status:** In progress
- **Milestone:** M3
- **Crates:** `mao-terminal`; scripts in `shell-integration/`
- **Related:** [input-autocomplete](input-autocomplete.md), [file-tree](file-tree.md), [ADR 0002](../decisions/0002-native-input-editor.md)

## Goal

Let the terminal know **where the prompt is, when a command is running, its exit code, and the cwd**. Needed by the input editor, autocomplete, the file tree and cwd inheritance for new panes.

## Scope

Sequences emitted by our scripts (compatible with the de facto standard used by VS Code, WezTerm, iTerm2):

| Sequence | Meaning |
|---|---|
| `OSC 133;A ST` | Prompt starts |
| `OSC 133;B ST` | Prompt ends / input starts |
| `OSC 133;C ST` | Command execution starts |
| `OSC 133;D;<exit> ST` | Command finished with exit code |
| `OSC 7;file://<host>/<path> ST` | Current directory |
| `OSC 7770;open;file://<host>/<path> ST` | Mao-Term extension: show a file in the document viewer (sent by the `mao open <file>` shell function). The same `mao` function also has `mao oni [--ascii] [message]`, which prints Maō (with a speech bubble for the message) from `$MAO_INTEGRATION_DIR` ([mascot](mascot.md)) |
| `OSC 633;E;<cmd> ST` (or our own `OSC 1337`) | Executed command line (history) |

- Scripts: `mao.ps1` (pwsh and Windows PowerShell), `mao.bash`, `mao.zsh`, `mao.fish`.
- **Automatic injection** when spawning the shell (without touching user dotfiles): env var + startup args (`-NoExit -Command . mao.ps1`, `--rcfile` for bash, `ZDOTDIR` for zsh, `--init-command` for fish). Can be disabled.
- Documented manual install for those who prefer it (and for ssh).
- Parsing of these sequences in `mao-terminal` → per-session `ShellState` and `cwd`.

## Out of scope

- Automatic integration for remote ssh sessions (Future).
- cmd.exe (no integration → passthrough mode).

## Technical design

```rust
enum ShellState { Unknown, Prompt, Input, Running { started: Instant }, Finished { exit: i32 } }
```

- `alacritty_terminal` doesn't directly expose unknown OSCs → intercept on the I/O thread (light pre-scan of the stream or wrapping the parser's `Perform`). Decide in M3 and document.
- Where each script emits the marks: pwsh and bash wrap the prompt (`PS1`) for A/B; bash uses `PS0` (bash ≥ 4.4) for C since it has no preexec hook. zsh emits A in `precmd` and B from a `zle-line-init` hook (`add-zle-hook-widget`), because themes like powerlevel10k rebuild `PROMPT` in a precmd hook forced to run last, which drops marks embedded in `PS1`; zsh < 5.3 falls back to wrapping `PS1`.
- cwd fallback without integration: Linux `/proc/<pid>/cwd` of the foreground process; Windows has no reliable method → no cwd.

## Performance

- The OSC pre-scan must not reduce throughput by more than 3%.
- Shell hooks must add < 5 ms to the prompt.

## Acceptance criteria

- [ ] In pwsh, bash, zsh and fish: correct Prompt/Input/Running/Finished states, including Ctrl+C. *(pwsh: Windows ✅; bash 5.3 and zsh + powerlevel10k: Linux ✅ for prompt/command/exit marks, cwd and Ctrl+C (`tests/linux.rs`); fish pending.)*
- [ ] cwd updates after `cd`, `pushd`, `z`/`zoxide`.
- [x] Paths with spaces, Unicode and Windows drives (`C:\…`) work (URL-encoding in OSC 7). (Windows PowerShell 5.1 through ConPTY, `tests/integration.rs`: `mao dir ñ 日本 #1 %20 [x]`, `\\localhost\C$\Windows`, and a `subst` drive via `MAO_TEST_EXTRA_DIRS`. A share on this machine keeps its host: `file://localhost/C$/x` → `\\localhost\C$\x`.)
- [ ] Custom prompts (oh-my-posh, starship) keep working.
- [ ] Disabling integration leaves a classic terminal with no errors.

## Open questions

- Emit the command line with `OSC 633;E` (VS Code) or our own sequence?
- How to avoid the duplicated echo of the command sent by the native editor? (see ADR 0002)
