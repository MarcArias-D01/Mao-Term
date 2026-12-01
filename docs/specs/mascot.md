# Spec: Maō, the mascot

- **Status:** Done (v1)
- **Milestone:** Pre-M7 polish
- **Crates:** `mao-app` (`mascot.rs`, drawing in `chrome.rs`), `mao-render` (rounded rects), `mao-config`
- **Related:** [shell-integration](shell-integration.md), [workspace-layout](workspace-layout.md)

## Goal

A small pixel-art oni samurai (Maō, 36×38 px, sprite in `mascot.rs`) that peeks out of the
corner of a pane now and then. It is fun, and it is useful: it tells you when a long command
finished, and whether it worked, even if you were looking at another tab.

## Scope

- **Long command finished**: when a command that ran for at least `min_seconds` (default 10)
  ends, Maō peeks out with green eyes (exit 0) or red eyes (non-zero), and a speech bubble:
  the command line, the duration, the exit code, and the tab when it was not the active one.
- **Easter eggs**: a few command lines get a one-liner when they start (`rm -rf`,
  `git push --force`, `sudo`).
- **Summon Maō** palette action: shows him with a random greeting.
- Moods: idle (blinks), thinking (eyes scan), success (green), error (red).
- Click on Maō or the bubble dismisses him. Settings screen toggle; `[mascot]` config section.
- **`mao oni [--ascii] [message]`** shell command: prints Maō into the terminal output, as half
  blocks (`▀▄█`) in 24-bit color (36 columns × 19 lines) or as plain ASCII art. With a message,
  he says it in a speech bubble beside his face (word-wrapped at 40 columns, at most 9 lines in
  color / 8 in ASCII, then cut with `…`; the ASCII bubble uses only ASCII characters).

## Out of scope

- Agent finished notifications (agents panel only samples while it is open; later).
- Animation while a long command is running (Thinking while waiting).
- Sounds, dragging him around, other characters.

## Behavior

- Appears at the bottom-right of the pane that triggered him (above its input box), or of the
  focused pane when that pane is in another tab. He rises from behind the bottom edge (~200 ms),
  stays ~5 s (6 s for a summon), and sinks back.
- A new event replaces the current one (no queue).
- Never takes focus; hidden while the palette or the settings screen are open.
- `[mascot] enabled = false` turns him off (palette summon still works).

## Technical design

- `mascot.rs`: the sprite (palette-indexed strings), `Mood`, `Mascot` (current appearance:
  anchor pane, mood, lines, start time) and pure time logic: `offset(now)` for the slide,
  `frame(now)` for blink/scan, `next_wake(now)`, `expired(now)`. Unit tested without a GPU.
- Timing: the input editor stamps `Pane::command_started` when it submits a line (the
  PowerShell and bash integration scripts don't send OSC 133;C); `CommandStart` stamps it for
  commands typed straight to a shell that sends that mark (fish). `CommandEnd` (OSC 133;D)
  measures it. The command line is the one the editor submitted (`Pane::running`). Quips are
  checked on submit.
- Drawing: each run of same-colored pixels in a sprite row is one UI rect, on the top UI layer,
  clipped by hand at the pane's bottom edge for the peek animation. The bubble is a rounded rect.
- `mao oni`: `shell-integration/oni.ans` (generated from `SPRITE` by `ansi_art`, SGR only on
  color changes, ~7 KB) and `oni.txt` (the ASCII art in `ASCII_ART`). The test
  `oni_art_files_are_up_to_date` fails when they drift from the sprite
  (`MAO_UPDATE_ART=1 cargo test -p mao-app oni_art` rewrites them). The injector writes both
  next to the shell scripts and exports their folder as `MAO_INTEGRATION_DIR`; each shell's
  `mao` function prints the file. Every art line is padded to one width, so for a message the
  function (`__mao_oni` / `__MaoOni`) only appends the bubble's rows from the face row on. The
  `.ps1` stays pure ASCII (Windows PowerShell reads it in the ANSI code page): its box characters
  are `[char]` codes, and it switches the console to UTF-8 while it writes. Wide characters (CJK,
  emoji) in the message are counted as one column, so they misalign the bubble's right edge.
- Timers: `about_to_wait` sets `ControlFlow::WaitUntil(next_wake)` only while Maō is shown,
  otherwise `ControlFlow::Wait`.

## Performance

- Hidden (almost always): no timers, no drawing, 0% idle CPU.
- Shown: ~60 fps only during the 200 ms slides; 8 fps while idle/thinking (blink/scan); no wakeups
  for success/error until he leaves. At most ~1 400 quads (far fewer after merging runs).

## Acceptance criteria

- [x] A command running ≥ `min_seconds` shows Maō with ✓/✗, duration and exit code.
- [x] Shorter commands show nothing.
- [x] Finishing in a background tab shows him in the active tab, naming the tab.
- [x] Easter-egg commands get a line when they start.
- [x] "Summon Maō" in the palette.
- [x] Click dismisses him; toggle in Settings and `[mascot]` in config.toml.
- [x] Idle CPU stays 0% when he is hidden (no `WaitUntil` scheduled).
- [x] `mao oni` prints him in color and `mao oni --ascii` in plain ASCII (verified in PowerShell 5.1 in Mao-Term).
- [x] `mao oni <message>` adds the speech bubble, wrapped and cut (verified: PowerShell 5.1 in Mao-Term; bash in Git Bash and zsh in WSL Ubuntu with the same output; fish untested).
