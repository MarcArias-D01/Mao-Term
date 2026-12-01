# ADR 0009: Remote panel data over a second system `ssh` running a POSIX script

- **Status:** Accepted
- **Date:** 2026-12-01

## Context

[Remote sessions](../specs/remote-sessions.md): when a pane is connected over SSH, the file tree,
monitor and agents panels must show the server. The interactive `ssh` stream belongs to the user's
shell; we can't multiplex panel data into it without breaking "a terminal is still a terminal".
So Mao-Term needs its own channel to the server.

## Options

1. **Second system `ssh` process** running `sh -s` with a small script (line protocol). Uses the
   user's `~/.ssh/config` as-is (ProxyJump, keys, agent, known hosts). On Linux/macOS clients,
   OpenSSH multiplexing (`ControlMaster`) lets it reuse the interactive login. Win32-OpenSSH does
   not support multiplexing (long-standing open issue), so on Windows it is a second login and
   needs non-interactive auth (keys/agent).
2. **Rust SSH client** (e.g. `russh`): same behavior on both OSes, but we'd re-implement config
   semantics (ProxyJump, Match, IdentityAgent…) and still do a second login.
3. **Helper binary uploaded to the server** (VS Code Remote style): fastest and richest, but
   installs software on the user's servers and needs builds per architecture.

## Decision

Option 1. No new dependency, no server-side install for panel data, and it behaves exactly
like the user's own `ssh`. The only server change is the optional, explicit *Install integration*
(shell script for OSC 7 / prompt marks).

## Consequences

- ✅ Works with any config the user's `ssh` works with; servers need only `sh` + coreutils (`/proc` for the monitor).
- ✅ Linux clients: no extra login for connections opened from Mao-Term (multiplexed).
- ❌ Windows clients: a second login; password-only servers can't feed the panels (clear message).
- ❌ Connections typed by hand (`ssh web1` without Mao-Term's options) aren't multiplexed: second login on Linux too.
- ⚠️ The script must stay POSIX `sh` (dash, busybox) and cheap; tested against dash and bash.
