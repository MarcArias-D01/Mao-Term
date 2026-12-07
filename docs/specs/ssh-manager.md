# Spec: SSH manager

- **Status:** Done
- **Milestone:** Pre-M7 polish
- **Crates:** `mao-ssh` (new), `mao-complete`, `mao-app`
- **Related:** [input-autocomplete](input-autocomplete.md), [workspace-layout](workspace-layout.md), [document-editing](document-editing.md), [remote-sessions](remote-sessions.md), [ADR 0008](../decisions/0008-ssh-config-source-of-truth.md)

## Goal

Reach your servers without remembering addresses: Mao-Term lists the SSH hosts you already
have, suggests them as you type `ssh`, and connects with one click. The hosts live in the
standard OpenSSH config file (`~/.ssh/config`, `%USERPROFILE%\.ssh\config` on Windows), which
you edit in a Mao-Term document tab, so everything keeps working with `ssh` anywhere else.

## Scope

- **Host list** read from `~/.ssh/config` (and the files it `Include`s), plus hosts seen in
  `~/.ssh/known_hosts`.
- **Autocomplete**: hosts as arguments of `ssh`, `scp`, `sftp`, `rsync`, `mosh`, `ssh-copy-id`.
- **SSH panel** in the sidebar (4th panel button): list, connect, open the config to edit.
- **Palette**: *Connect to SSH Host…* (fuzzy picker), *Show SSH Hosts*, *Edit SSH Config*.

## Out of scope

- A form to add/edit hosts: you edit the file itself (see [document-editing](document-editing.md)).
  Mao-Term never writes `~/.ssh/config` on its own, except creating it empty on *Edit SSH Config*.
- Storing passwords or passphrases; an SSH client of our own (we run the system `ssh`).
- Hashed `known_hosts` entries (`|1|…`): they can't be read back, so they are skipped.
- Groups/folders, tags, colors per host, port forwarding UI (Future).
- Remote files, monitor and agents of the connected server: [remote-sessions](remote-sessions.md).

## Behavior

### Host list

- Sources, in order: `Host` blocks of the config (one entry per non-wildcard pattern;
  `*`, `?`, `!` patterns are only defaults, not entries), then `known_hosts` names not already
  listed (marked *known host*; `[host]:port` → host + port).
- Each entry shows the alias and `user@hostname:port` (port only when not 22), resolved as
  OpenSSH would for `HostName`, `User`, `Port`: first value wins, `Host *` defaults apply.
- Reloaded automatically when the config (or an included file) changes on disk, including
  saves from the document editor.
- No config file: the panel shows an empty state with *Edit SSH config* (creates `~/.ssh/config`
  — `~/.ssh` 0700, file 0600 on Linux — and opens it).

### Autocomplete

- After `ssh ` → hosts, detail `user@hostname`. Also after `user@` (`ssh root@we` → `root@web1`).
- `scp`/`rsync`: hosts inserted as `alias:` (the remote path follows); local paths still offered.
- `ssh` options (`-p`, `-i`, `-L`, `-J`…) in the built-in spec, like other commands.

### SSH panel (`Ctrl+Shift+4`, palette *Show SSH Hosts*)

- Header: `SSH` + host count; button *Edit SSH config* (opens it in an editable document pane).
- Rows: alias (bold) and `user@hostname:port` dimmed; known hosts dimmed further. Hosts with an
  open connection in some tab get a dot (see [remote-sessions](remote-sessions.md)).
- Click / Enter: **connect** — a new tab whose shell runs `ssh <alias>` through the input editor
  (it goes to history, Maō sees it, the local shell is back after `exit`). Tab titled `⇄ <alias>`
  while `ssh` runs. The line is submitted once the new shell's prompt has been quiet for 150 ms
  (max 2 s): prompt themes redraw right after showing it, and typing into that redraw garbles the
  echoed line. Without shell integration or with the editor off, it is typed straight into the shell.
  On Linux/macOS the command also carries the shared-login options (`[ssh] reuse_login`, see
  [remote-sessions](remote-sessions.md)), so the panels don't log in again. It also carries
  keepalive options (`[ssh] keepalive = 30` → `-o ServerAliveInterval=30 -o ServerAliveCountMax=4`;
  `0` = none), so a session that prints nothing for minutes (an agent thinking) is not dropped by a
  NAT, VPN or firewall. Command-line options win over `~/.ssh/config`, so a user who tunes it per
  host there sets `keepalive = 0`.
- Right click: *Connect*, *Connect in split right*, *Copy ssh command*, *Edit in SSH config* (opens
  the file that defines the host; jumping to its `Host` line comes with [document-editing](document-editing.md)).
- Type-ahead filters the list.

### Palette

- *Connect to SSH Host…*: fuzzy list (alias + `user@hostname`); Enter → new tab, Ctrl+Enter → split right.

## Technical design

- **`mao-ssh`** (new domain crate, no GPU, unit tested): read-only parser.
  - `parse(text)`: `Host`, `Match`, `Include` and `Keyword value` / `Keyword=value` lines
    (keywords case-insensitive, quoted values, `#` comments), with line numbers.
  - `load(ssh_dir) -> Hosts`: follows `Include` (relative to `~/.ssh`, `~` expanded, `*`/`?` in
    file names, depth ≤ 16, cycles ignored) and reads `known_hosts`.
  - `Host { alias, hostname, user, port, file, line, origin: Config | KnownHost }`.
- **Threading**: loading on a worker thread; result as `UserEvent::Ssh(Hosts)`. Loaded at
  startup; a `notify` watcher on `~/.ssh` (only that folder, debounced) reloads it.
- **`mao-complete`**: `ArgKind::Host` (`ssh`, `sftp`, `mosh`, `ssh-copy-id`) and
  `ArgKind::HostOrPath` (`scp`, `rsync`) in `builtin.toml`; `Engine::set_ssh_hosts(Vec<HostHint>)`
  like `set_executables`, so `mao-complete` does not depend on `mao-ssh`.
- **`mao-app`**: `Panel::Ssh` + activity button (Codicon `remote` / Segoe `Globe`), drawing in
  `panels.rs`, actions `ShowPanel(Panel::Ssh)`, `ConnectSsh`, `EditSshConfig`. Connecting reuses
  the "submit at first prompt" path of `MAO_DEBUG_SUBMIT`, per pane.
- **Platform**: same path on both OSes (home dir + `.ssh`); `ssh` must be on `PATH` (Windows 10+
  ships the OpenSSH client). Unix permissions under `#[cfg(unix)]` in `platform/`.

## Performance

- Load (worker): < 5 ms for a 500-line config + 2 000 known hosts. Idle: one directory watcher.
- Completion over the cached list: < 1 ms for 1 000 hosts.
- Panel closed: nothing runs.

## Acceptance criteria

- [x] Hosts from `~/.ssh/config` and its `Include`s appear with `user@hostname:port`; `Host *` defaults applied; wildcard patterns not listed.
- [x] Unhashed `known_hosts` entries appear as known hosts; hashed ones are skipped.
- [x] `ssh we<Tab>` completes `web1`; `ssh root@we<Tab>` → `root@web1`; `scp f web<Tab>` → `web1:`.
- [x] Clicking a host opens a tab titled with its alias running `ssh <alias>`; after `exit` the local shell is back.
- [x] Saving `~/.ssh/config` (in Mao-Term or elsewhere) updates the panel and completion within 1 s.
- [x] *Edit SSH config* creates a missing file (0600 on Linux) and opens it editable.
- [x] *Connect to SSH Host…* connects; `Ctrl+Shift+4` toggles the panel.
- [x] Works on Windows (OpenSSH client) and Linux; idle CPU 0%. (Windows 11, `System32\OpenSSH`: panel, completion and connecting checked live.)

## Open questions

- None blocking.
