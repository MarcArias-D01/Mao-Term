# ADR 0011 — Typing while a command runs goes to the input box

- **Status:** Accepted
- **Date:** 2026-12-02
- **Changes:** [ADR 0002](0002-native-input-editor.md) (passthrough mode), for `[input] position = "bottom"` on Unix

## Context

With the bottom box, whatever is typed while a command runs appeared in the output instead of
the box, and stayed in the shell's own line editor afterwards. The user expects to always
write in the box.

## Options

1. Keep passthrough and move what the program did not read to the box at the next prompt.
2. Always type in the box; Enter queues the line for the next prompt.
3. Guess whether the program is reading the keyboard.

## Decision

Option 2, only while the terminal is in plain line mode (`ICANON` and `ECHO` set, read from the
PTY on each key press):

- Programs that read keys themselves (REPLs, fzf, pagers, zle) or turn the echo off (`sudo`, any
  password prompt) get the keys directly. A password must not be shown in the box nor end up in
  the history.
- For the rest (`[y/n]` questions, `cat`), `Ctrl+Shift+I` or a click on the output switches to the
  program until the next prompt; a click on the box switches back.
- `Ctrl+C` always reaches the program, and drops the queued lines. `Ctrl+\`, and `Ctrl+Z`/`Ctrl+D`
  with an empty box, reach it too.

Windows keeps passthrough: ConPTY does not tell whether the echo is off.

## Consequences

- ✅ One place to write, as in the rest of the bottom mode.
- ❌ Plain `[y/n]` prompts need the shortcut or a click.
- ❌ A password typed *before* the program turns the echo off goes to the box.
- ❌ Windows and Linux differ.
