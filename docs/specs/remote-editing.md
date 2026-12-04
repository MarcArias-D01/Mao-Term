# Spec: Editing server files

- **Status:** Done (v1)
- **Milestone:** Post-M7 (after [remote-sessions](remote-sessions.md))
- **Crates:** `mao-remote` (`agent.sh`, `Request`, `parse::{read, Cksum}`), `mao-app` (`remote.rs`, `docpane.rs`, `app.rs`)
- **Related:** [document-editing](document-editing.md), [remote-sessions](remote-sessions.md), [ADR 0009](../decisions/0009-remote-data-channel.md), [ADR 0012](../decisions/0012-saving-server-files.md)

## Goal

Fix a config or a script on a server right where you are looking at it: open it from the file
tree (or `mao open` on the server), click, type, `Ctrl+S`. The same editor as local files, without
`nano`/`vim` in the pane or copying files back and forth.

## Scope

- Server files opened in a document pane become editable under the same rules as local ones
  ([document-editing](document-editing.md)): text/code (Markdown in *Source*), lossless decoding.
  Plus: read whole (≤ 8 MB, the remote read limit) and **writable by the login user** (the read
  reply says so).
- `Ctrl+S` saves to the server. All editing features (undo, find & replace, encodings, line
  endings, close/quit guards) behave as for local files.
- **Safe save on the server**: the new contents go to a temporary file next to the original and
  replace it in one step (rename) when possible; the file keeps its permissions (mode). When the
  folder isn't writable or the file is a symlink, a hard link or owned by someone else, the file
  is rewritten in place instead, so links, owner and ACLs stay as they are (as `vim` does; the
  price is that a connection lost mid-write can leave that file half written).
- **Conflict check on save**: the save carries a checksum (POSIX `cksum`) of the server version
  the edit started from. If the file changed on the server since, nothing is written and the
  header warns *Changed on web1 — F5 reloads it, Ctrl+S overwrites it*. A second `Ctrl+S`
  overwrites.
- Following ([remote-sessions](remote-sessions.md) *Live server files*) stops while the document
  has unsaved edits or a save is under way, and starts again after it.
- Saving never creates a file (a file deleted on the server meanwhile: *not a regular file*).

## Out of scope

- `sudo` / root-owned files (`/etc/...` as a normal user): shown *read-only: no permission*.
  Future, needs its own design (password prompt, `sudo -n`, `sudoedit`).
- Creating, renaming, deleting, uploading, downloading files from the tree (Future).
- Files over 8 MB (*read-only: too large*), binary files (no editor, as locally).
- Password-only servers on Windows clients (no channel; see ADR 0009).
- Saving while offline / a queue of saves for later: if the server is unreachable, the save fails
  and the document stays unsaved.

## Behavior

- Opening a server file shows it as today. If it is editable, clicking in the text starts editing
  (as for local files). Otherwise the header says why: *read-only: no permission*, *read-only:
  too large*.
- Header while editing: `web1:/srv/app/config.toml`, plus the usual `Ln, Col`, indentation, line
  ending and encoding; the tab shows `● ⇄ web1 · config.toml` while there are unsaved edits.
- `Ctrl+S`: the header shows *Saving to web1…*; then the `●` goes away. On failure the document
  stays dirty and the header shows the reason (*Not saved on web1: permission denied*, *…: no
  space left on device*, *…: connection lost*). `Ctrl+S` tries again.
- Closing a pane or quitting with an unsaved or still-saving server file asks first, as for local
  files (*Save and Close* waits for the server).
- `F5` with unsaved edits only reloads to resolve a conflict (takes the server version, read again
  from the server).

## Technical design

- **Server first, then the local copy.** The document lives in a local copy
  (`<temp>/mao-term-remote/<host>/…`). `Ctrl+S` on a server file sends the editor's bytes
  (encoding, line endings, final newline kept by `Buffer::to_bytes`) to the server
  (`Remotes::save`). When the server has them, the local copy is written with the existing
  `DocService::save`, whose `Saved` event marks the pane saved, so close-after-save and the
  watcher's "our own save" check work as for local files. A conflict calls
  `DocPane::on_conflict`; a failure `on_saved(Err)`.
- **Upload over the existing channel** (ADR 0012): `open <path>` makes a temporary file next to
  the target (`mktemp`, mode copied with `cp -p`), or under `$TMPDIR` when the folder isn't
  writable; `put <base64>` lines of 48 KiB (36 KiB raw, so each decodes alone) append to it;
  `commit <expected|-> <sent>` checks what arrived against `sent`, the current file against
  `expected` (`crc.size` from `cksum`; `-` = overwrite), then renames the temporary file over a
  plain file we own with one link, or else rewrites the file in place (`cat tmp > file`). Every
  outcome removes the temporary file. The agent keeps the save's state in shell variables, so
  `Remotes` runs one save per server at a time (others wait in a queue). Only POSIX tools plus
  `mktemp`, `base64`, `head -c` (as already used).
- **Writes off the UI thread**: `Channel` writes requests from its own thread (an `mpsc` of
  lines), so a save of megabytes never blocks the UI on the `ssh` pipe.
- **Read reply** starts with `<size> <w|->`: the whole size (larger than what came = cut at the
  limit → *too large*) and whether `[ -w ]`.
- **`cksum` on the client** (`parse::Cksum`): the CRC-32/POSIX of `cksum`, kept incrementally
  per followed file (initial read, each appended `tail`, each save), so the expected checksum
  needs no round trip. Unit tested against the tool's values.
- **Follow**: no `tail` requests while the document is dirty or saving; after a save the follow
  offset and checksum are the saved bytes.
- Testing hook: `MAO_DEBUG_OPEN=ssh:<host>:<path>` opens a server file at startup;
  `MAO_DEBUG_TYPE` types into it once loaded (`{save}` = Ctrl+S).

## Performance

- Nothing changes while no server file is being saved (no new requests, no timers).
- Saving: one request per 36 KiB plus `open`/`commit`, written by the channel's thread; the UI
  never waits. **Measured**: 2 MB saved in 0.83 s through Windows `ssh` to a local `sshd` (dash),
  including the conflict check.
- The other panels' requests (monitor, tree) share the channel and wait behind an upload; a save
  of a large file may delay them for its duration.

## Acceptance criteria

- [x] Open a config on a server, edit, `Ctrl+S`: the server file has exactly the typed changes, same mode, CRLF kept. (Live: Windows client → `sshd` in WSL, `MAO_DEBUG_OPEN=ssh:…` + `MAO_DEBUG_TYPE`; `od -c` shows only the typed line added with CRLF, mode 640 kept, no temporary file left. UTF-16 goes through the same `Buffer::to_bytes` as local saves. Also edited and saved by hand from a Linux client, Hyprland/Wayland.)
- [x] A file changed on the server after opening is not overwritten by `Ctrl+S`: the conflict warning shows; `F5` takes theirs, a second `Ctrl+S` keeps yours. (Agent: conflict and overwrite over real `ssh` (`saves_over_ssh`) and under `sh`; pane: `server_files_edit_only_when_unlocked`. Not clicked live.)
- [x] A file the user can't write opens as *read-only: no permission*; nothing is sent. (Live: a 444 file; typing and `{save}` changed nothing on the server.)
- [x] Saving a symlinked file changes the target, the link stays a link; a hard link keeps both names. (Under `dash` on Linux; `saves_files` test on Unix CI.)
- [ ] Killing the connection during a save (safe rename case) leaves the server file with the old or the new contents, never half, and the document dirty with *connection lost*. (By construction: the rename is the only change and runs after the whole upload is checked; `fail_uploads` on close. Not exercised live.)
- [ ] Closing / quitting with an unsaved server file asks first. (Same guards as local files: `is_modified` stays true until the server has the file. Not exercised live.)
- [x] Agent changes tested through the real script under `dash` and `bash`. (`dash` in WSL: mode, symlink, hard link, read-only, conflict, cleanup; Git Bash `bash`: save, conflict, garbled upload, missing file.)

## Open questions

- None. (Decided: rewrite in place when the safe rename isn't possible, as `vim` does; `sudo` and files over 8 MB stay out of v1.)
