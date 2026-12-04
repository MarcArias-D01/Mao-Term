# Spec: Editing server files

- **Status:** Draft
- **Milestone:** Post-M7 (after [remote-sessions](remote-sessions.md))
- **Crates:** `mao-remote` (`agent.sh`, `Request`), `mao-app` (`remote.rs`, `docpane.rs`, `app.rs`)
- **Related:** [document-editing](document-editing.md), [remote-sessions](remote-sessions.md), [ADR 0009](../decisions/0009-remote-data-channel.md), [ADR 0012](../decisions/0012-saving-server-files.md)

## Goal

Fix a config or a script on a server right where you are looking at it: open it from the file
tree (or `mao open` on the server), click, type, `Ctrl+S`. The same editor as local files, without
`nano`/`vim` in the pane or copying files back and forth.

## Scope

- Server files opened in a document pane become editable under the same rules as local ones
  ([document-editing](document-editing.md)): text/code (Markdown in *Source*), lossless decoding,
  not truncated. Plus: ≤ 8 MB (the remote read limit) and **writable by the login user** (the
  read reply says so).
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
  has unsaved edits, and starts again after a save or a reload.

## Out of scope

- `sudo` / root-owned files (`/etc/...` as a normal user): shown *read-only (no permission)*. Future,
  needs its own design (password prompt, `sudo -n`, `sudoedit`).
- Creating, renaming, deleting, uploading, downloading files from the tree (Future).
- Files over 8 MB, binary files.
- Password-only servers on Windows clients (no channel; see ADR 0009).
- Saving while offline / a queue of saves for later: if the server is unreachable, the save fails
  and the document stays unsaved.

## Behavior

- Opening a server file shows it as today. If it is editable, clicking in the text starts editing
  (as for local files). Otherwise the header says why: *read-only (no permission)*, *read-only
  (truncated)*, *read-only (binary)*.
- Header while editing: `web1:~/app/config.toml ●`, plus the usual `Ln, Col`, indentation, line
  ending and encoding.
- `Ctrl+S`: the header shows *Saving to web1…*; then the `●` goes away. On failure the document
  stays dirty and the header shows the reason (*Not saved on web1: permission denied*, *…: no
  space left on device*, *…: connection lost*). `Ctrl+S` tries again.
- Closing a pane or quitting with an unsaved or still-saving server file asks first, as for local
  files.
- `F5` with unsaved edits only reloads to resolve a conflict (takes the server version).

## Technical design

- **Reuse the local save path.** The document already lives in a local copy
  (`<temp>/mao-term-remote/<host>/…`). `Ctrl+S` saves that copy with the existing
  `DocService::save` (encoding, line endings, final newline kept), and then uploads the copy's
  bytes. A server document counts as saved only when the upload succeeded (`DocPane` gets an
  upload state: idle / uploading / failed(msg) / conflict).
- **Upload over the existing channel** (ADR 0012): the file goes base64-encoded in lines of at most
  48 KB (`put <token> <chunk>`, appended to a temporary file next to the target, or under `$TMPDIR`
  when the folder isn't writable), then `commit <token> <cksum> <path>`: the agent checks the
  current file's `cksum` against the expected one (`-` = overwrite), checks the temporary file's
  size and `cksum` against what was sent, and replaces the file (rename, or `cat tmp > file` in
  place, see *Scope*). Every failure removes the temporary file. Only POSIX tools: `base64 -d`,
  `cksum`, `cp -p`, `mv`, `cat`, `rm`.
- **Read reply** gains a line with the file's `cksum` and whether it is writable (`[ -w ]`), so
  the app knows the starting version and if editing is allowed.
- **`cksum` on the client**: the CRC of POSIX `cksum`, implemented in `mao-remote::parse`
  (~20 lines, unit tested against known values), to compute the expected checksum of what the
  user loaded / last saved without another round trip.
- **Follow**: no `tail` requests while the document is dirty or uploading; after a save the follow
  offset is the uploaded size.

## Performance

- Nothing changes while no server file is being edited (no new requests, no timers).
- Saving a 100 KB config: one upload of ~135 KB base64 + one commit; target < 1 s on a LAN, the
  UI never waits (everything arrives as channel events).
- Saving an 8 MB file: ~11 MB over the channel; slow on purpose-built shells (`read` is byte by
  byte); measured and documented, not optimized in v1.
- The other panels' requests (monitor, tree) share the channel and wait behind an upload; a save
  of a large file may delay them for its duration.

## Acceptance criteria

- [ ] Open `~/app/config.toml` on a server from the tree, edit, `Ctrl+S`: the server file has
      exactly the typed changes (byte check with `cmp`), same mode, CRLF/UTF-16 kept.
- [ ] A file changed on the server after opening is not overwritten by `Ctrl+S`: the conflict
      warning shows; `F5` takes theirs, a second `Ctrl+S` keeps yours.
- [ ] A file the user can't write opens as *read-only (no permission)*; nothing is sent.
- [ ] Saving a symlinked file changes the target, the link stays a link.
- [ ] Killing the connection during a save (safe rename case) leaves the server file with the old
      or the new contents, never half, and the document dirty with *connection lost*.
- [ ] Closing / quitting with an unsaved server file asks first.
- [ ] Agent changes tested through the real script under `dash` and `bash` (unit/integration tests).

## Open questions

- None. (Decided: rewrite in place when the safe rename isn't possible, as `vim` does; `sudo` and files over 8 MB stay out of v1.)
