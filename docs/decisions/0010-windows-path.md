# ADR 0010: The Windows installer puts Mao-Term on the user's PATH and Explorer's menu, through a custom NSIS template

- **Status:** Accepted
- **Date:** 2026-12-02

## Context

After installing on Windows ([packaging](../specs/packaging.md)), `mao-term` was not found from
other shells, and typing `mao-term` in Explorer's address bar started it through the Start-menu
shortcut, whose working folder is the install folder, not the folder being browsed.

cargo-packager 0.11.8's NSIS config has a `preinstallSection` hook but nothing for the uninstaller,
and its default template does not touch `PATH`. NSIS strings are limited to 1024 characters
(`NSIS_MAX_STRLEN`); real user `PATH`s are often longer (1.2–1.8 kB seen), so editing it with NSIS
string functions can silently cut it.

## Options

1. **Custom NSIS template** (a copy of cargo-packager's default) that adds the install folder to
   `HKCU\Environment\Path` on install and removes it on uninstall, the edit done by PowerShell.
2. **`preinstallSection` only**: adds to `PATH`, but uninstalling leaves a dead entry behind.
3. **App Paths** registry key (`HKCU\…\App Paths\mao-term.exe`): Explorer's address bar and
   `Win+R` find it, but shells (cmd, PowerShell, bash) don't use App Paths.
4. **Do nothing**; document adding the folder to `PATH` by hand.

## Decision

Option 1. `crates/mao-app/assets/windows/installer.nsi` is cargo-packager 0.11.8's default
template plus two blocks marked `Mao-Term:` (macro `MaoTermPath`, used at the end of `Section
Install` and at the start of `Section Uninstall`). PowerShell opens `HKCU\Environment`, reads
`Path` without expanding `%VAR%` references, adds or removes the install folder (compared
ignoring case and a trailing `\`), writes it back as `REG_EXPAND_SZ` only if it changed, and the
installer broadcasts `WM_SETTINGCHANGE "Environment"` so new shells see it.

The same blocks register *Open in Mao-Term* in Explorer's right-click menu (per user, under
`HKCU\Software\Classes\{Directory,Directory\Background,Drive}\shell\MaoTerm`), running
`mao-term.exe --cwd "%V"`; the uninstaller deletes those keys.

Why a menu entry: checked live, Explorer's address bar starts `mao-term` with the install folder
as its working folder (on `PATH` and also with an App Paths key, which was tried and dropped),
unlike `cmd`/`powershell` in `System32`. The program can't learn the browsed folder, so the
folder comes as an argument from a verb whose `%V` Explorer fills in.

## Consequences

- ✅ `mao-term` works from any new shell; *Open in Mao-Term* opens in the folder right-clicked.
- ⚠️ Typed in Explorer's address bar, `mao-term` opens at home, not in the folder being browsed.
- ⚠️ On Windows 11 the entry is under *Show more options* (the new menu needs a packaged app
  with an `IExplorerCommand` handler).
- ✅ Long `PATH`s and `%VAR%` entries are preserved; reinstalling doesn't duplicate the entry;
  uninstalling restores the value exactly (checked live with a 1.2 kB `PATH`).
- ❌ We maintain a copy of cargo-packager's template: on a cargo-packager upgrade, start from
  its new default and re-apply the `Mao-Term:` blocks.
- ⚠️ Shells already open keep their old environment until restarted (normal on Windows).
- ⚠️ Only for `installMode = "currentUser"` (HKCU); a per-machine install would need the
  machine environment and admin rights.
