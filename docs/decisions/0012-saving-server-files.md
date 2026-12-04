# ADR 0012: Saving server files through the panel data channel

- **Status:** Accepted
- **Date:** 2026-12-04

## Context

[Editing server files](../specs/remote-editing.md) needs to write a file the user edited back to
an SSH server. The panels already talk to the server over a second system `ssh` running a POSIX
script ([ADR 0009](0009-remote-data-channel.md)), which until now only read (apart from the
explicit *Install integration*).

## Options

1. **Upload over the same channel**: the agent script gets `put` (base64 chunks into a temporary
   file) and `commit` (conflict check, verify, replace). No new login, same `ssh` config, same
   POSIX-only constraint.
2. **A separate `ssh host 'cat > tmp && mv …'` per save**: simpler framing and full speed, but on
   Windows clients (no multiplexing) every save is a new login, and password/2FA users can't use it.
3. **`scp`/`sftp`**: the standard tools, but the same extra login per save, no conflict check
   without another round trip, and `sftp` may be disabled on servers.

## Decision

Option 1. It reuses the one login the panels already have and lets the server check for a
conflict and replace the file in one request. Lines are at most 48 KB of base64 so even shells
with small line limits (busybox) cope.

## Consequences

- ✅ No extra login, works with any config the panels work with; conflict check and replace
  happen on the server, atomically where the file system allows.
- ✅ No new dependency; the client only adds the `cksum` CRC (a few lines).
- ❌ Slower than a raw copy for big files: POSIX `read` takes a pipe byte by byte (measured 2 MB in
  0.83 s to a local `sshd`; depends on the server). Fine for configs and scripts; the 8 MB limit
  bounds it.
- ✅ The channel writes requests from its own thread, so even a large save never blocks the UI.
- ⚠️ The script now writes user files: every path must be quoted, temporary files cleaned up on
  every failure, and the agent tested under `dash` and `bash`. The script's header ("nothing is
  installed or written") changes to say what it writes and when.
