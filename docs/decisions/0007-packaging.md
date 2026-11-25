# ADR 0007 — Installers with `cargo-packager`: NSIS (Windows), .deb + AppImage (Linux)

- **Status:** Accepted
- **Date:** 2026-11-24

## Context

Mao-Term is a single self-contained binary: themes, completion specs, shell-integration scripts and the icon are compiled in, and per-user config/data live in the OS user folders. Users still need an installer: Start-menu/desktop entry, icon, uninstall, upgrades, and a file that winget and Linux users can consume. It must run in CI on both OSes and stay cheap to maintain.

## Options

- **MSI with WiX (`cargo-wix`).** The Windows standard. WiX v6+ binaries fall under the Open Source Maintenance Fee for revenue-generating use; v5 is out of security support; `cargo-wix` targets the legacy v3. Linux would need separate tools.
- **Inno Setup (`.exe`).** Mature (VS Code uses it), good per-user installs. Since 6.5 its authors *request* a paid license for commercial use. Windows only; its own script language.
- **`cargo-packager` (CrabNebula, MIT/Apache-2.0).** One config in `Cargo.toml` for NSIS `.exe` (NSIS is zlib-licensed, downloaded and hash-checked by the tool), MSI (WiX v3), `.deb`, AppImage (linuxdeploy) and pacman. The NSIS template covers per-user install, Start menu + optional desktop shortcut, upgrade/reinstall page, closing a running instance, uninstaller with optional app-data removal.
- **Hand-written per format** (`cargo-deb`, linuxdeploy, NSIS script). Full control, three tools and three configs to maintain.

## Decision

`cargo-packager` (pinned version, installed with `cargo install --locked` in CI), configured in `[package.metadata.packager]` of `crates/mao-app/Cargo.toml`:

- **Windows → NSIS `.exe`**, `installMode = "currentUser"`: no admin, installs to `%LOCALAPPDATA%\Mao-Term`. The uninstaller offers (unticked) to delete config and history.
- **Linux → `.deb` + AppImage.** The `.deb` declares the libraries winit/wgpu load at runtime (`libxkbcommon0`, `libxkbcommon-x11-0`, `libvulkan1 | libegl1`); our own `.desktop` template adds `TerminalEmulator` and `StartupWMClass`. Built on the oldest supported Ubuntu runner so the glibc requirement stays low.
- **App identity.** `identifier` is also the Windows AppUserModelID the app sets at startup (`platform::APP_ID`, the one the installer gives the shortcut), so a pinned shortcut and the window share one taskbar button. On Linux the window's `app_id`/`WM_CLASS` is `mao-term`, matching `mao-term.desktop`, so Wayland shows the right name and icon. A unit test keeps `APP_ID` equal to `identifier`.
- **Release CI** (`.github/workflows/release.yml`): a `v*` tag builds every package on its OS and publishes a draft GitHub Release with `SHA256SUMS`; a manual run only uploads them as workflow artifacts. winget publishes the NSIS installer (manifest PR to `microsoft/winget-pkgs`, after the first release).

## Consequences

- ✅ One config and one command (`cargo packager --release`) for every format; no paid or fee-bearing toolchain.
- ✅ Per-user install without admin; upgrades in place; the running app is closed first.
- ✅ An MSI is one `formats` entry away if an organisation needs Group Policy deployment (WiX v3, no fee).
- ❌ `.exe` rather than MSI: less natural for managed enterprise deployment.
- ❌ We depend on the tool's NSIS template; changing it (e.g. adding to `PATH`) means maintaining a copy (`nsis.template`).
- ⚠️ Unsigned: SmartScreen warns on first run until we sign (Azure Trusted Signing or an OV certificate; `windows.signCommand` hooks it in).
- ⚠️ Packaging downloads NSIS / linuxdeploy at build time (pinned URLs and hashes inside the tool).
