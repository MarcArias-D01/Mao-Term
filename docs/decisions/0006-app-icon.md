# ADR 0006 — App icon: pixel-art source, embedded with `embed-resource`

- **Status:** Accepted
- **Date:** 2026-11-24

## Context

Mao-Term had no icon: the exe, the taskbar and Alt+Tab showed the generic Windows one. The icon should match Maō's pixel art and stay legible at 16 px.

## Decision

- **Design:** a dark, grey rounded terminal tile wearing Maō's kabuto horns, with a big `>_`. The source of truth is a 32×32 character grid in `crates/mao-app/assets/icon/make_icon.py`, which writes `mao.ico` (16–256 px; whole multiples of 32 scaled nearest-neighbour, the rest smoothed), `mao.png` (256 px) and `mao-64.rgba` (raw RGBA for Linux). The generated files are committed, so building needs no Python; re-run the script after editing the grid.
- **Exe icon (Windows):** `crates/mao-app/build.rs` compiles `assets/icon/mao.rc` (`1 ICON "mao.ico"`) with the [`embed-resource`](https://crates.io/crates/embed-resource) build dependency (MIT; it finds `rc.exe`, or uses `windres`/`llvm-rc` when cross-compiling). It is a no-op for other targets.
- **Window/taskbar icon:** `platform::app_icon()` loads resource 1 on Windows (`Icon::from_resource`, every size crisp) and the 64 px RGBA elsewhere (`Icon::from_rgba`; X11 shows it, Wayland ignores window icons — a `.desktop` file will cover it with packaging, M7).

## Alternatives

- `winresource`: similar, but needs a configured Windows SDK path more often; `embed-resource` is the one Alacritty uses.
- Decoding a PNG at runtime: adds an image crate to the binary for one 64 px icon.
- Only the window icon (no build step): Explorer and shortcuts would still show the generic exe icon.

## Consequences

- ✅ Same icon in Explorer, the taskbar, Alt+Tab and the title bar; no runtime dependency.
- ✅ Editing the icon is editing a text grid.
- ❌ One more build dependency (+ `vswhom`, `vswhom-sys`, `winreg` on MSVC hosts, all MIT); Windows builds need the SDK's `rc.exe`, already required by the MSVC toolchain.
