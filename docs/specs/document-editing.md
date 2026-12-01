# Spec: Editing in document panes

- **Status:** Approved
- **Milestone:** M5 (follow-up)
- **Crates:** `mao-docs`, `mao-input` (shared editing primitives), `mao-app`
- **Related:** [document-viewer](document-viewer.md), [ssh-manager](ssh-manager.md)

## Goal

Make quick changes to a text file — a config, a README, `~/.ssh/config` — right in the
document tab, without opening another editor. Not an IDE: a solid, fast plain-text editor.

## Scope

- Text and code documents (and Markdown in *Source* view) become editable. Images, binary and
  truncated (> 64 MB) files stay read-only.
- Caret and selection: click, Shift+click, drag, double click (word), triple click (line);
  arrows, `Ctrl+←/→` (word), Home/End (smart home), `Ctrl+Home/End`, PgUp/PgDn, Shift variants.
- Typing, Enter (keeps the indentation), Tab / Shift+Tab (indent/outdent selection; the file's
  indent style: tabs or N spaces, detected), Backspace/Delete, `Ctrl+Backspace/Delete` (word).
- Clipboard: `Ctrl+C/X/V`; `Ctrl+A`; `Ctrl+D` duplicate line, `Alt+↑/↓` move line(s).
- Undo/redo (`Ctrl+Z`, `Ctrl+Y` / `Ctrl+Shift+Z`), grouped by typing bursts.
- Save `Ctrl+S`: atomic (temp + rename), keeps encoding (UTF-8 / UTF-16 with BOM), line endings
  (CRLF/LF, as detected) and a final newline if the file had one. Unix permissions preserved.
- Dirty state: `●` in the tab and the header; closing a dirty pane asks *Save / Discard / Cancel*.
- Find & replace: the existing `Ctrl+F` bar gets a replace field (`Ctrl+H`): replace, replace all.
- Highlighting refreshed while typing (only the edited lines and the ones after them, in the
  background for big files).
- External change while clean → reload (as today); while dirty → a bar: *File changed on disk —
  Reload / Keep mine* (saving with *Keep mine* overwrites).
- New files: *Edit SSH config* and similar actions can open a path that doesn't exist yet;
  it's created on first save.

## Out of scope

- Multiple carets, code folding, LSP / completion, minimap, vim/emacs keymaps (Future, maybe never).
- Rendered-Markdown editing (edit in *Source* view).
- Remote files ([remote-sessions](remote-sessions.md) v1 is read-only for files).

## Behavior

- Opening a document still shows it read-only-looking (no caret) until you click in the text or
  press a key that edits; there is no separate "edit mode" toggle.
- A read-only document (image, binary, truncated, no write permission) shows *read-only* in the
  header; typing does nothing.
- The status bar shows `Ln, Col`, indentation (`Spaces: 4` / `Tabs`), line ending and encoding
  while a document pane is focused.

## Technical design

- **Buffer**: rope (`ropey`, MIT; to be confirmed against `rust-conventions`) in `mao-docs`, plus
  an edit log for undo/redo. The current `TextDoc` (styled logical lines) becomes a view built
  from the rope: an edit rebuilds only the affected lines' styles.
- **Highlighting**: syntect parse state cached per line; after an edit, re-highlight from the
  first changed line until the state matches the cached one again (usually a few lines).
  Big jumps (pasting 10 MB) go to the `DocService` worker; plain text shows meanwhile.
- **Editing logic** (caret movement, word boundaries, indentation) in `mao-docs::edit`, pure and
  unit tested; shares word-boundary rules with `mao-input`.
- **Save** on the `DocService` worker; the watcher ignores the change it caused (by mtime + hash).
- **`mao-app`**: `DocPane` gets a caret, the dirty flag and key routing (keys go to the document
  when it has focus, before terminal keybindings except global ones like `Ctrl+Shift+P`).

## Performance

- Keystroke → frame < 5 ms in a 10 MB file (no full relayout: only the changed rows).
- Memory: rope + per-line highlight state, ~1.5× file size on top of today's view.
- Idle: 0% CPU, as today.

## Acceptance criteria

- [ ] Edit and save `~/.ssh/config`; `git diff`-style byte check shows only the typed changes (CRLF file stays CRLF, UTF-16 stays UTF-16).
- [ ] Undo/redo restores exact states, including after save.
- [ ] Closing a dirty tab asks before discarding.
- [ ] External change while dirty shows the bar; nothing is lost without a choice.
- [ ] Typing in a 10 MB log stays under 5 ms per keystroke (release).
- [ ] Images/binaries stay read-only.

## Open questions

- Rope crate (`ropey` vs a simple gap buffer of lines): decide in the implementation, ADR if it adds a dependency.
