# Spec: Remote sessions (SSH)

- **Status:** In progress (detection, labels, files, monitor, agents done; remote integration and multiplexing pending)
- **Milestone:** Post-M7 (after [ssh-manager](ssh-manager.md))
- **Crates:** `mao-remote` (new), `mao-terminal`, `mao-sysmon`, `mao-agents`, `mao-fs`, `mao-app`
- **Related:** [ssh-manager](ssh-manager.md), [shell-integration](shell-integration.md), [file-tree](file-tree.md), [system-monitor](system-monitor.md), [agents-panel](agents-panel.md), [ADR 0009](../decisions/0009-remote-data-channel.md)

## Goal

When a pane is connected to a server over SSH, the side panels follow you there: the file tree
shows the server's folders, and the monitor and agents panels show the server next to your PC,
always labeled so you know which machine you are looking at.

## Scope

- **Detection**: a pane is *remote* from the moment the input editor submits an `ssh` command
  (host = the alias as typed, `mao_ssh::host_of_command`) or the shell reports a directory on
  another host (OSC 7). It is local again on a local OSC 7, or — for a server that reports
  nothing — when the `ssh` command ends. (Not from the process tree: the sampler only runs while
  the agents/monitor panels are open, and the label must always be right. `ssh` typed with the
  editor off is only seen once the server reports its directory.)
- **Data channel** (ADR 0009): Mao-Term runs a second, background `ssh` to that host executing
  a small POSIX `sh` script that answers requests on stdin/stdout. Nothing installed on the
  server for this.
- **File tree**: shows the server's files for a focused remote pane: expand folders, open a file
  in a document pane (read-only, ≤ 8 MB), *Copy path*, drag a path into the terminal, `cd` on
  double click (types `cd <path>` into the remote shell).
- **Remote cwd**: followed when the remote shell reports it (OSC 7 with the server's hostname),
  which needs Mao-Term's integration on the server: one-click *Install integration on <host>*.
- **System monitor**: a host switcher at the top — *This PC* | *web1* | … (one per connected
  server); it follows the focused pane's machine when that changes. Linux servers: CPU, memory,
  swap, network, disks, uptime, OS, top processes (no kill on a server's process).
- **Agents panel**: grouped by machine — *This PC*, then one group per connected server — using
  the same detectors on the server's process list.
- **Labels everywhere**: a host chip (`⇄ web1`, accent color) in the tab, the pane's input-box
  context line, the file-tree header (`web1:~/app`) and the status bar.

## Out of scope

- Writing remote files, upload/download, drag & drop between machines (Future).
- Non-Linux servers for the monitor (macOS/BSD/Windows servers: files and agents only if `sh`, `ls`,
  `ps` exist; monitor shows *not supported*).
- Nested hops typed inside the remote shell (`ssh a` then `ssh b` on `a`): we see only `a`.
- `mosh`, `tmux` attach semantics, containers (`docker exec`) — Future.
- Password-only servers on Windows (see ADR 0009): files/monitor/agents show *Needs key-based
  login* with a hint (`ssh-copy-id`).

## Behavior

### Connecting and status

- When a pane becomes remote, its tab gets the host chip at once. The channel starts only when a
  panel that needs it is shown (file tree with that pane focused, monitor, agents).
- Channel states shown in the panel header: *connecting…*, *connected*, *needs key-based login*,
  *disconnected (retry)*. Errors never pop up dialogs.
- When the `ssh` process ends, the pane is local again; the channel closes after 30 s without use.

### File tree

- Focused pane remote → tree root = remote cwd if known, else the remote home (`~`). Header
  `web1:~/app` with the host chip. Focus a local pane → local tree again (each keeps its expansion
  state).
- Listing is on demand (expanding a folder), gitignore not applied remotely (v1), hidden files
  as locally.

### Remote integration (one click, per server)

- Shown in the tree header when the remote cwd is unknown: *Follow folders: install integration on
  web1*. It copies Mao-Term's script for the server's shell (bash/zsh/fish) to
  `~/.config/mao-term/` on the server and appends one line to its rc file, guarded so it only
  emits marks in an interactive shell. Shows exactly what it will change before doing it.
  *Uninstall* removes both.
- With it, the remote shell also sends prompt marks: the input editor (history, Maō, command
  timing) works in remote panes. Remote path completion is out of scope (v1 offers no paths there).

### Monitor and agents

- Monitor: switcher chips; sampling of a server runs only while its chip is selected and the
  panel is open (every 2 s, like local).
- Agents: the remote group refreshes with the panel's normal cadence; clicking a remote agent
  focuses the pane connected to that server.

## Technical design

- **`mao-terminal`**: OSC 7 naming another machine is `ShellEvent::HostCwd { host, path }` (local =
  empty, `localhost`, or this machine's name — `/proc/sys/kernel/hostname` / `COMPUTERNAME`, full
  or short). Before, the host was dropped on Linux and a server's path was taken as local (bug,
  fixed). On Windows, outside an SSH session, a foreign host is a file share (`unc_path`).
- **Detection**: `pane::Remote` (`host`, server `cwd`, `reports`), driven by `Remote::on_submit` /
  `Remote::on_event` (pure, unit tested). While remote, path completion offers no local files
  (`Request::paths = false`).
- **`mao-remote`** (new):
  - `Channel::open(host)`: spawns `ssh -T -o BatchMode=yes [-o ControlPath=…] <host> sh -s`, writes
    the bootstrap script, then a line protocol: request `id verb args`, response framed lines.
    Verbs: `ls <path>`, `stat`, `cat <path> <max>`, `sys` (reads `/proc/stat`, `/proc/meminfo`,
    `/proc/loadavg`, `df -P`), `ps` (`ps -eo pid,ppid,pcpu,rss,comm,args`), `home`, `install`/`uninstall`.
  - One reader thread per channel; results to the UI as `UserEvent::Remote(host, …)`.
  - `Pool`: one channel per host, shared by panes connected to it; closed after 30 s unused.
  - Linux/macOS clients: connections opened by Mao-Term (SSH panel, palette) add
    `ControlMaster=auto`, `ControlPath=<runtime dir>/mao-%C`, `ControlPersist=60` so the channel
    reuses the login. Windows: no multiplexing in Win32-OpenSSH → separate login with keys/agent.
- **`mao-sysmon`/`mao-agents`**: parsing of `/proc` text and `ps` output as pure functions over
  strings (shared with the local Linux sampler where possible) → same `Snapshot`/`Agent` types
  tagged with a `Machine` (local | host).
- **`mao-fs`**: the same `Tree` (pure state) holds a server's folders: `Files` keeps one tree per
  machine and swaps them with the focused pane; listings come from the channel
  (`Tree::needs_listing`), no watcher (a folder is listed again when re-opened). Server files open
  from a copy in `<temp>/mao-term-remote/<host>/…`, read-only (`DocPane::remote`).
- **App** (`remote.rs`): `Remotes` = one channel per host; `sync(needs)` opens what the panels on
  screen need, samples every 2 s, closes after 30 s unused; timers only while needed.
- **Agent script**: `ps` replies carry the core count, so CPU % is a share of the whole server
  even when only the agents panel asks. `ls` fails only for an unreadable folder (a broken
  symlink inside is just an entry).

## Performance

- No remote pane: nothing runs (no channels, no threads).
- Remote pane, panels closed: no channel.
- Monitor open on a server: one request per 2 s, < 4 KB per response; server-side cost of reading
  `/proc` + `ps` ≈ that of `top`.
- UI thread never waits on the network: everything arrives as events; stale responses dropped.

## Acceptance criteria

- [x] `ssh web1` in a pane shows the host chip in the tab within 2 s; `exit` removes it. (Tab, input box and status bar; simulated server OSC 7 live, `ssh` lifecycle in unit tests.)
- [x] With that pane focused, the file tree lists the server's home; expanding folders and opening a text file work. (Listing verified live against a local test `sshd`; opening a file and `cd` on double click implemented, not clicked live.)
- [ ] After *Install integration*, `cd /var/log` on the server moves the tree there; *Uninstall* restores the rc file byte for byte.
- [x] The monitor switcher shows *This PC* and *web1*; web1's CPU/memory match `top` on the server within a few %. (Live against a local test `sshd`: same numbers as the local monitor of that machine.)
- [x] An agent (e.g. Claude Code) running on the server appears under *web1* in the agents panel.
- [x] A remote OSC 7 path is never used as a local path (new pane / file tree).
- [ ] Linux client: no second password/2FA prompt for connections opened from Mao-Term.
- [ ] Windows client with key auth: works; password-only server: clear *Needs key-based login* message.
- [ ] No remote pane → 0 extra threads, 0% idle CPU.

## Open questions

- How often to refresh remote agents when only the agents panel is open (2 s like local, or 5 s)?
- Should *Install integration* also be offered from the SSH panel's context menu?
