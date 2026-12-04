# Spec: Remote sessions (SSH)

- **Status:** Done (v1; `dash` untested)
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
  in a document pane (≤ 8 MB; editable when writable, see [remote-editing](remote-editing.md)), *Copy path*, drag a path into the terminal, `cd` on
  double click (types `cd <path>` into the remote shell).
- **Live server files**: a server file shown in the active tab is checked every 2 s while a pane
  is still connected to its server; what was appended is added to the view (logs grow like
  `tail -f`, and the viewer stays at the end if scrolled there). A file that shrank (rotated,
  rewritten) is read again from the start. `F5` reads the file again from the server.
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

- Creating/deleting remote files, upload/download, drag & drop between machines (Future). Editing: [remote-editing](remote-editing.md).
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

- Offered by a *Follow folders* button in the tree header while the server doesn't report its
  folder (and its login shell is bash, zsh or fish), and by the palette (*Install Integration on
  Server…* / *Uninstall Integration from Server…*, for the focused pane's server). A confirmation
  names the exact change (*Install on web1: add 3 lines to ~/.zshrc*). It copies Mao-Term's
  script for that shell and `mao oni`'s art to `~/.config/mao-term/` and appends a marked block
  (`# >>> mao-term integration >>>` … `<<<`) with one line, active only in interactive shells.
  The scripts don't load the user's rc again when the rc is what loads them (`MAO_FROM_RC`), so
  there is no recursion. *Uninstall* removes the block and the folder; if the rc wasn't touched
  since, it is restored byte for byte from the copy kept at install time.
- Maō announces the result (and to reconnect or `exec $SHELL -l` to start using it).
- `mao open <file>` on the server opens that server file in the viewer (editable as from the tree).
- With it, the remote shell also sends prompt marks, used for following folders and for Maō's
  long-command notices. Mao-Term's input editor and bottom box stay **off** in a remote pane (the
  server's prompt shows as in any terminal, and keys — Tab included — go to the server's shell,
  whose completion and history know the server; ours don't).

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
  - Linux/macOS clients (`[ssh] reuse_login = true`, default): connections opened by Mao-Term
    (SSH panel, palette) add `-o ControlMaster=auto -o ControlPath=$XDG_RUNTIME_DIR/mao-ssh-%C
    -o ControlPersist=60`, and so does the channel, which then reuses that login. The channel
    waits 3 s before its first try (so the pane's `ssh` makes the shared connection first) and,
    if it still can't log in, retries every 10 s (the user may have been typing a password).
    Windows: no multiplexing in Win32-OpenSSH → separate login with keys/agent.
- **`mao-sysmon`/`mao-agents`**: parsing of `/proc` text and `ps` output as pure functions over
  strings (shared with the local Linux sampler where possible) → same `Snapshot`/`Agent` types
  tagged with a `Machine` (local | host).
- **`mao-fs`**: the same `Tree` (pure state) holds a server's folders: `Files` keeps one tree per
  machine and swaps them with the focused pane; listings come from the channel
  (`Tree::needs_listing`), no watcher: a folder is listed again when re-opened, and while the
  Files panel shows a server its folders on screen are listed again every 3 s in place (the old
  listing stays until the new one arrives; an unchanged one causes no redraw). Server files open
  from a copy in `<temp>/mao-term-remote/<host>/…` (`DocPane::remote`), saved back through the channel ([remote-editing](remote-editing.md)).
- **Following** (`Remotes`, `Needs::follow`): the agent's `tail <offset> <max> <path>` replies with
  the file's size and only the bytes past `offset` (base64), capped so the copy stays ≤ 8 MB. New
  bytes are appended to the local copy, and the viewer's own watcher reloads it — no second
  reload path. A reply for an offset that a reload (`F5`) has since moved is dropped. In-place
  edits that don't change the size aren't seen until `F5` (logs only grow).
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
- Files panel on a server: one `ls` per folder on screen every 3 s (root + expanded ones).
- Server file shown: one `tail` request per 2 s per file; the reply is a size line plus only the
  new bytes. Nothing while it isn't in the active tab or its server's panes are closed.
- UI thread never waits on the network: everything arrives as events; stale responses dropped.

## Acceptance criteria

- [x] `ssh web1` in a pane shows the host chip in the tab within 2 s; `exit` removes it. (Tab, input box and status bar; simulated server OSC 7 live, `ssh` lifecycle in unit tests.)
- [x] With that pane focused, the file tree lists the server's home; expanding folders and opening a text file work. (Listing verified live against a local test `sshd`; opening a file and `cd` on double click implemented, not clicked live.)
- [x] After *Install integration*, `cd /var/log` on the server moves the tree there; *Uninstall* restores the rc file byte for byte. (Install/uninstall through the real script in a scratch `$HOME`: rc with/without final newline, empty, missing, and edited after install; rc-loaded scripts checked for recursion and marks in bash and zsh; the tree follows the server's OSC 7, verified with a simulated one. Not run against a real server's rc.)
- [x] The monitor switcher shows *This PC* and *web1*; web1's CPU/memory match `top` on the server within a few %. (Live against a local test `sshd`: same numbers as the local monitor of that machine.)
- [x] An agent (e.g. Claude Code) running on the server appears under *web1* in the agents panel.
- [x] A remote OSC 7 path is never used as a local path (new pane / file tree).
- [x] Linux client: no second password/2FA prompt for connections opened from Mao-Term. (Live against a local test `sshd`: one login in its log for the pane and the panels together.)
- [x] Windows client with key auth: works. (Windows 11, real servers, key without passphrase, no ssh-agent: panes, files, monitor and agents.)
- [x] Password-only server on a Windows client: clear *Needs key-based login* message. (Live: the pane asks for the password; the side channel closes with `NeedsKeyLogin` and the panels say so.)
- [x] A file created on the server shows up in the file tree within ~3 s without collapsing the folder. (Live: Windows client, real server.)
- [x] A log on the server that keeps growing updates in its document pane within ~2 s and stays at the end; a rotated (truncated) log starts over; `F5` reads it again. (Live: Windows client, real server, a log appended every second. `tail` verb also tested through the real script under `sh` — appended bytes, `max` cap, truncation.)
- [x] No remote pane → 0 extra threads, 0% idle CPU. Measured with a remote pane too (release, 10 s idle): explorer 2 ticks, agents 13, monitor showing the server 7 (local sampling stops meanwhile).

## Pending

- Testing the agent script with `dash`/busybox.

## Open questions

- None (agents refresh every 2 s like local; *Install integration* lives in the tree header and
  the palette).
