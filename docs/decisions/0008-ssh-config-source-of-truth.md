# ADR 0008: SSH hosts live in `~/.ssh/config`, edited as a file

- **Status:** Accepted
- **Date:** 2026-12-01

## Context

The SSH manager ([spec](../specs/ssh-manager.md)) needs a list of hosts that autocomplete and
the SSH panel can read, and that the user can add to and edit.

## Options

1. **Own list in `config.toml`**: full control (groups, colors), but invisible to `ssh` in other
   terminals, and duplicates what most users already keep in `~/.ssh/config`.
2. **`~/.ssh/config`, edited through a form** that rewrites `Host` blocks: friendly, but Mao-Term
   would write a file users care about (comments, `Match`, `Include`, odd layouts), needing a
   round-trip parser and careful tests.
3. **`~/.ssh/config`, edited as a file** in Mao-Term's document pane (made editable,
   [document-editing](../specs/document-editing.md)); Mao-Term only reads it.

## Decision

Option 3. `mao-ssh` is a read-only parser; the user edits the file with the full syntax
available. A directory watcher picks up the changes.

## Consequences

- ✅ Hosts work with `ssh <alias>` anywhere; existing hosts appear with no setup.
- ✅ Mao-Term never rewrites the user's SSH config: no risk of mangling it.
- ✅ No new dependency (`notify` is already used by `mao-fs`/`mao-docs`).
- ❌ Adding a host means writing a `Host` block by hand (a snippet in *Edit SSH config* helps).
- ❌ Per-host extras (color, group) would need a separate Mao-Term file later.
