# Spec: Packaging and installers

- **Status:** In progress
- **Milestone:** M7
- **Crates:** `mao-app` (packaging config, `platform::APP_ID`)
- **Related:** [ADR 0007](../decisions/0007-packaging.md), [ADR 0006](../decisions/0006-app-icon.md)

## Goal

Someone who is not a Rust developer can install Mao-Term with a normal installer, find it in the Start menu / app launcher with its icon, update it by installing a newer version, and uninstall it cleanly.

## Scope

- Windows: NSIS installer `mao-term_<version>_x64-setup.exe` (~7 MB), per-user (no admin).
- Linux: `.deb` (Debian/Ubuntu) and `.AppImage` (any distro), x86_64.
- Release workflow: tag `v<version>` → draft GitHub Release with all packages and `SHA256SUMS`.
- App identity: Windows AppUserModelID, Linux `app_id`/`WM_CLASS` + `.desktop`.

## Out of scope

- Code signing (later; see ADR 0007).
- winget manifest submission (after the first public release), Flatpak, Snap, AUR, rpm, MSI.
- Auto-update inside the app.
- ARM64 builds.

## Behavior

**Windows.** Running the setup shows the language-aware wizard: install folder (default `%LOCALAPPDATA%\Mao-Term`; a folder the user cannot write to, such as `C:\Program Files`, is refused on that page with a message, since the setup has no admin rights), Start-menu folder, finish page with *Run Mao-Term* and *Create desktop shortcut*. Re-running a newer setup offers to upgrade in place; if Mao-Term is running it asks to close it (it closes every `mao-term.exe`, dev builds included; silent installs do it without asking). *Settings → Apps* lists Mao-Term with its icon and version; uninstalling removes the program and shortcuts and, only if the user ticks it, the config (`%APPDATA%\mao-term`) and history (`%LOCALAPPDATA%\mao-term\data`). The pinned taskbar shortcut and the open window are one button. The install folder goes on the user's `PATH` (removed on uninstall), so `mao-term` runs from any shell. Explorer's right-click menu has *Open in Mao-Term* on folders, drives and a folder's empty space (`mao-term --cwd <folder>`; on Windows 11 under *Show more options*); also removed on uninstall. (Typing `mao-term` in Explorer's address bar starts it, but Explorer gives it the install folder, not the one being browsed, so it opens at home.) Silent install: `setup.exe /S` (`/NS` no shortcuts, `/R` start it after, `/D=<dir>` last). The uninstaller leaves `HKCU\Software\Mao-Term\Mao-Term` (the previous install folder, reused by the next install).

**Linux.** `sudo apt install ./mao-term_<version>_amd64.deb` installs `/usr/bin/mao-term`, `mao-term.desktop` (category *TerminalEmulator*) and the hicolor icons (32–256 px). The AppImage runs after `chmod +x`. On Wayland the window shows the Mao-Term name and icon because its `app_id` is `mao-term`.

**Developers.**

```sh
cargo install cargo-packager --version 0.11.8 --locked   # once
cd crates/mao-app && cargo packager --release --formats nsis        # Windows
cd crates/mao-app && cargo packager --release --formats deb,appimage # Linux
```

Packages land in `target/release/`. Releasing: bump `version` in the root `Cargo.toml`, write `docs/releases/v<version>.md` (it heads the release notes), commit, `git tag v<version>`, push the tag, review and publish the draft release.

## Technical design

- Config in `[package.metadata.packager]` of `crates/mao-app/Cargo.toml` (paths relative to the crate). `beforePackagingCommand` builds `--release --locked`.
- Windows `PATH` ([ADR 0010](../decisions/0010-windows-path.md)): `assets/windows/installer.nsi` is cargo-packager 0.11.8's NSIS template plus blocks marked `Mao-Term:` that add the install folder to the user's `PATH` on install and remove it on uninstall (PowerShell edits `HKCU\Environment\Path`; NSIS strings would cut a long `PATH`), and the *Open in Mao-Term* verbs under `HKCU\Software\Classes\{Directory,Directory\Background,Drive}\shell\MaoTerm`. On a cargo-packager upgrade, re-apply them to the new default template.
- Icons: `assets/icon/make_icon.py` also writes `assets/icon/linux/mao-{32,48,64,128,256}.png` for the hicolor theme; the NSIS installer uses `mao.ico`.
- `assets/linux/mao-term.desktop`: Handlebars template for the `.desktop` file.
- `platform::init_process()` (before any window) sets the AppUserModelID on Windows; `platform::window_attributes()` sets the Wayland/X11 name on Linux.
- AppImage: cargo-packager caches `AppRun` with mode 0764, and appimagetool (since 2026-11) refuses an `AppRun` that others can't execute. The workflow puts `AppRun` in the cache with mode 0755 before packaging; locally: `chmod 755 ~/.cache/.cargo-packager/AppImage/AppRun-x86_64`.
- The packaging step retries up to 3 times: cargo-packager's tool downloads from GitHub release assets fail now and then (NSIS: status 618).
- `.deb` `Maintainer` comes from `authors` in the packager config.
- `.github/workflows/release.yml`: matrix `windows-latest` (nsis) and `ubuntu-22.04` (deb, appimage; oldest runner → lowest glibc); checks the tag equals the Cargo version; prints `ldd` of the Linux binary; a final job drafts the release.

## Performance

No runtime cost: one Win32 call at startup on Windows; a window attribute on Linux. Installer size ≈ compressed binary (LZMA).

## Acceptance criteria

- [x] `cargo packager --release --formats nsis` produces a setup `.exe` on Windows (verified: 7.0 MB, 0.1.0).
- [x] Silent install (`/S`) puts `mao-term.exe` in the install folder, a Start-menu shortcut (AUMID = `identifier`, listed by `Get-StartApps`) and an *Apps* entry with icon, version and publisher; uninstall removes them and keeps config/history.
- [x] The installed app starts (GPU, shell, logs OK).
- [x] Windows: after installing, `mao-term` runs from a new shell; reinstalling doesn't duplicate the `PATH` entry; uninstalling restores `PATH` exactly. (Verified live with `/S`: 1.2 kB `PATH`, `REG_EXPAND_SZ` kept.)
- [x] Windows: right-click a folder, a drive and a folder's empty space → *Open in Mao-Term* opens in that folder (verified live, including `C:\`); uninstalling removes the entries.
- [ ] The window groups with its pinned Start-menu shortcut in the taskbar (manual check).
- [ ] `.deb` installs on Ubuntu 22.04+ and the launcher shows Mao-Term with its icon.
- [x] AppImage starts on a desktop distro without installing anything (verified: Arch, Wayland, 9.4 MB, 0.1.0).
- [x] A `v*` tag produces a draft release with the three packages and `SHA256SUMS` (verified: v1.0.0).

## Open questions

- Reverse-DNS identifier: `io.github.marcarias-d01.mao-term` follows the GitHub repo; change it before the first public release if the project gets its own domain (changing it later splits taskbar pins).
