# Spec: Editing in document panes

- **Status:** Done (v1)
- **Milestone:** M5 (follow-up)
- **Crates:** `mao-docs` (`edit`, `text`, `service`), `mao-app` (`docpane.rs`)
- **Related:** [document-viewer](document-viewer.md), [ssh-manager](ssh-manager.md)

## Goal

Make quick changes to a text file — a config, a README, `~/.ssh/config` — right in the
document tab, without opening another editor. Not an IDE: a solid, fast plain-text editor.

## Scope

- Text and code documents (and Markdown in *Source* view) become editable. Images, binary,
  truncated (> 64 MB) files and files that don't decode losslessly (invalid UTF-8) stay read-only:
  saving them back would change bytes the user never touched.
- Caret and selection: click, Shift+click, drag, double click (word), triple click (line);
  arrows, `Ctrl+←/→` (word), Home/End (smart home), `Ctrl+Home/End`, PgUp/PgDn, Shift variants.
- Typing (also AltGr characters: `@`, `#`, `€`…), Enter (keeps the indentation), Tab / Shift+Tab
  (indent/outdent; the file's indent style, tabs or N spaces, detected), Backspace/Delete,
  `Ctrl+Backspace/Delete` (word).
- Clipboard: `Ctrl+C/X/V` (and `Ctrl+Shift+V`); `Ctrl+A`; `Ctrl+D` duplicate line(s),
  `Alt+↑/↓` move line(s) (in a document, instead of moving focus between panes).
- Undo/redo (`Ctrl+Z`, `Ctrl+Y` / `Ctrl+Shift+Z`), one step per word typed / run of deletes.
- Save `Ctrl+S`: atomic (temp file in the same folder + rename), keeps the encoding (UTF-8, UTF-8
  with BOM, UTF-16 LE/BE), each untouched line's own ending (new lines get the file's most
  common one; mixed files stay mixed), the final newline or its absence, Unix permissions, and
  follows symlinks (the target is replaced, not the link).
- Dirty state: `●` in the tab and the header; closing a dirty pane asks *Save and Close / Close
  Without Saving / Cancel*; quitting with unsaved documents asks *Quit Without Saving N Files /
  Cancel*.
- Find & replace: `Ctrl+H` opens the `Ctrl+F` bar with a replace field (`Find: … → Replace: …`,
  `▏` marks the field that has the keys). Tab switches fields; Enter in the replace field replaces
  the current match and moves to the next; Ctrl+Enter replaces all (one undo step). Matches are
  found on the raw text (what gets replaced), case-insensitive, and drawn where they are shown.
- External change while clean → the new text is taken (caret kept); while dirty → the header
  warns *Changed on disk — F5 reloads it, Ctrl+S keeps yours*. Our own save coming back through
  the watcher is recognized (same text as saved) and changes nothing.

## Out of scope

- Multiple carets, code folding, LSP / completion, minimap, vim/emacs keymaps (Future, maybe never).
- Rendered-Markdown editing (edit in *Source* view).
- Remote files: see [remote-editing](remote-editing.md) (same editor, saved to the server).
- Creating files from the editor (*Edit SSH config* creates `~/.ssh/config` before opening it).

## Behavior

- Opening a document shows it as before (no caret; arrows/Space/PgUp scroll) until you **click
  in the text**: then the caret (a beam) appears and keys edit. `Esc` collapses the selection,
  and a second `Esc` leaves editing (keys scroll again). Starting on a click, not on any key, means
  Space-to-scroll in a document you are only reading never edits it.
- A read-only document shows *read-only* in the header; typing does nothing.
- While editing, the header shows `Ln, Col`, indentation (`Spaces: 4` / `Tabs`), line ending
  (`LF`/`CRLF`) and encoding. (In the header rather than the status bar: it belongs to that pane.)
- `F5` reloads; with unsaved edits it only does so to resolve a conflict (taking the disk version).

## Technical design

- **Buffer** (`mao-docs::edit::Buffer`): a `Vec` of raw lines, each with its own ending
  (`Lf`/`Crlf`/none for the last). No rope dependency: inserting or removing a line moves
  pointers, which is cheap enough (measured below). The last empty line after a final newline is
  a real line (the caret can go there).
- **Edits** all go through one `splice(start, end, text)` primitive; undo records the removed and
  inserted raw text (with real line endings), so undo restores bytes exactly. Groups: consecutive
  typing (until a space after a word) or deleting; anything else is its own step. Dirty = the
  current undo state differs from the saved one (`mark_saved_at` handles typing during a save).
- **View**: the document's raw text (`Document::source`, with its `Encoding` and an `editable` flag)
  becomes the editor; the shown `TextDoc` is built from it (tabs expanded, controls visible —
  `text::clean_line`) and styled from the loaded highlighting. Positions map between raw and
  shown text with `text::display_offset` / `raw_offset`. Each edit reports which lines changed
  (`Splice`), and only those lines are restyled (`StyledText::restyle` keeps the colors around
  the edit) and re-wrapped (`layout::layout_lines`); later rows just shift.
- **Highlighting**: 120 ms after the last edit, the whole text goes to the `DocService` worker
  (`DocService::highlight`, newest request per path wins) and comes back as a `Document` tagged
  with the edit version; it is used only if the text hasn't changed since. Not above 4 MB (as
  when loading). Simpler than incremental parse-state caching and never blocks typing.
- **Save** on the worker (`DocService::save` → `DocEvent::Saved { version, result }`).
- **`mao-app`**: key mapping in `on_edit_key` (before the viewer keys; global shortcuts like
  `Ctrl+Shift+P` still work), timers through `about_to_wait` only while a highlight is pending,
  close/quit guards. Testing hook: `MAO_DEBUG_TYPE` (see the terminal-emulation skill).

## Performance

- Keystroke → frame < 5 ms in a 10 MB file. **Measured: ~0.1 ms** (9 MB log, release, edit +
  drawing every visible row; `typing_in_a_big_file`, ignored test).
- Memory: the raw text again on top of today's view (~2× the file for text documents).
- Idle: 0% CPU, as today (the highlight timer exists only for 120 ms after typing).

## Acceptance criteria

- [x] Edit and save `~/.ssh/config`; byte check shows only the typed changes (CRLF file stays CRLF, UTF-16 stays UTF-16). (Live: a CRLF config with a tab, saved with a new line → CRLF and tab kept, mode 600 kept; UTF-16 and mixed endings in unit tests.)
- [x] Undo/redo restores exact states, including after save (unit tests).
- [ ] Closing a dirty tab asks before discarding. (Implemented; not exercised live yet.)
- [x] External change while dirty shows the warning; nothing is lost without a choice (unit tests).
- [x] Typing in a 10 MB log stays under 5 ms per keystroke (release): ~0.1 ms.
- [x] Images/binaries (and lossy or truncated text) stay read-only.
- [x] Find & replace (unit test on text with tabs; replace one, replace all, undo).

## Open questions

- None.
