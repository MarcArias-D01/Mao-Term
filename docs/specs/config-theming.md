# Spec: Configuration, themes and keybindings

- **Status:** In progress
- **Milestone:** M0 (minimal) → M7 (complete)
- **Crates:** `mao-config`
- **Related:** all

## Goal

Everything configurable through a readable text file, with hot reload, and good defaults so nothing needs touching.

## Scope

- `config.toml` file:
  - Windows: `%APPDATA%\mao-term\config.toml`
  - Linux: `$XDG_CONFIG_HOME/mao-term/config.toml` (`~/.config/…`)
- Hot reload on save; config errors are shown in a notice without breaking anything (last valid config is kept).
- Sections: `font`, `theme`, `window`, `terminal` (scrollback, cursor), `shell` (profiles: program, args, env, integration on/off), `input` (editor on/off, auto menu), `sidebar`, `agents` (detectors), `sysmon`, `keybindings`.
- **Themes** in TOML files (`themes/<name>.toml`): 16 ANSI colors + background, foreground, cursor, selection + UI colors. Bundled themes: default dark and light + a few popular ones. Optionally follow the OS light/dark theme.
- **Keybindings**: `[[keybindings]] key = "ctrl+shift+t", action = "NewTab"`; disable with `action = "None"`.
- Shell profiles selectable when creating a tab (pwsh, cmd, WSL, bash…). On Windows, detect WSL distros.
- Open the config from the palette (`Preferences: Open config`).

## Implemented (themes)

- `theme = "<name>"` at the top level of `config.toml` (built-in or `<config dir>/themes/<name>.toml`, matched ignoring case/spaces/dashes) + optional `[colors]` overrides (`background`, `foreground`, `cursor`, `selection`, `ansi`). A `[theme]` table of colors (older configs) still works.
- Theme file = `name` (optional, defaults to the file name) + the five color keys. Built-in: Mao Dark, Tokyo Night, Catppuccin Mocha, Dracula, Nord, Gruvbox Dark, One Dark, Rosé Pine, Solarized Dark, Solarized Light, GitHub Light (`crates/mao-config/themes/`).
- Palette → *Select Theme…*: swatches, live preview while moving (terminals, chrome, editor, documents), Enter writes `theme = "…"` into `config.toml` keeping the rest of the file, Esc restores. *Open Themes Folder* creates/opens the folder.
- UI colors are derived from the theme (accent = cursor color); no separate UI keys yet.
- Window look (`[window]`): `decorations = "custom"` (Windows default: no OS title bar; tabs double as the title bar with minimize/maximize/close, drag to move, double click to maximize, 5 px invisible resize border, rounded corners and shadow) or `"system"`; `opacity` (Windows default 0.78), `tint` (0–1, default 1) and `backdrop = "acrylic" | "mica" | "none"`. Translucency = DX12 swapchain on a DirectComposition visual with premultiplied alpha; with a material, `DwmExtendFrameIntoClientArea` so the backdrop covers the window (retracted with `none`: an extended frame without material is painted black); with the custom title bar, `SetWindowThemeAttribute` stops DWM painting its native caption, which would otherwise ghost through behind ours). `tint` sets the premultiplied background color from `theme × opacity` (0, plain opacity) to the full theme color (1): result = color + (1 − opacity) × desktop, so dark areas behind keep the theme color (light themes: lower it); cell/chrome backgrounds take the opacity, popups stay opaque. Falls back to opaque if the surface has no alpha. Linux (Hyprland/Wayland): system frame and opaque by default; `decorations = "custom"` works (plain –, □, × buttons at the top right); `backdrop` has no effect (the compositor provides blur).
- **Settings screen** (gear button, `Ctrl+,`, palette → *Open Settings*): modal card with theme and font pickers, font size, opacity, theme tint, glass effect (Windows only; hidden elsewhere, where the compositor owns blur), title bar, sidebar side (`[sidebar] position = "left" | "right"`), input position, smart editor, suggestions and padding. Every change applies live and is written to `config.toml` with `toml_edit` (comments and layout kept); *Open config.toml* / *Open Themes Folder* for the rest. The card header shows the running version (`Mao-Term 1.3.0`, from the crate version) on the right. Keyboard: ↑↓ select, ←→ change, Enter/Space activate, Esc close. `MAO_CONFIG_DIR` points to another config folder (tests).
- **Hot reload** (`mao_config::watch`): the config folder is watched (`notify`, 150 ms debounce) and `config.toml` (or a `themes/*.toml`) is loaded again on a worker thread. Every open window follows the file, so windows no longer keep diverging copies where the last one to save wins. Live: theme/colors, font family and size, opacity, tint, backdrop, title bar, sidebar side, input position, editor, suggestions, mascot, padding; the rest (shell, scrollback, window size, detectors…) applies to new tabs / the next start. Reloads read before this window's own last save are dropped as stale. An invalid file is logged and the current config kept. Saves are atomic (temp file + rename, through symlinks) so a reload never reads half a file. On Linux the surface always has alpha (free for Wayland/X11 compositors), so opacity changes live from any value and all windows look alike; on Windows it can only go below 1 live if the window started translucent (the swapchain kind is chosen at creation).
- **Your own theme** (Settings → *Your own theme* → *New from current*, or palette → *New Theme from Current…*): the palette asks for a name; Enter writes `<config dir>/themes/<slug>.toml` with the colors on screen (theme + `[colors]` overrides), commented, never overwriting (`-2`, `-3`… if the file name is taken; a name that is already a theme is refused with a message from Maō). The new theme becomes the active one (`theme = "…"` saved) and its file opens editable in a document pane: every Ctrl+S applies it live through the hot reload. While editing, a reload whose theme cannot be loaded (typo, half-typed color) is ignored, so the window keeps its colors instead of falling back to the default theme.
- Pending: in-app notice for an invalid config (only logged for now), follow OS light/dark, keybindings, shell profiles.

## Out of scope

- Graphical settings UI (M7).
- Cloud sync.

## Example

```toml
[font]
family = "JetBrains Mono"
size = 13.0

theme = "Tokyo Night"

[colors]          # optional overrides
cursor = "#ff9e64"

[shell]
default = "pwsh"

[[shell.profile]]
name = "pwsh"
program = "pwsh.exe"
args = ["-NoLogo"]

[input]
editor = true
auto_menu = false

[[keybindings]]
key = "ctrl+shift+t"
action = "NewTab"
```

## Technical design

- `serde` with `#[serde(default)]` everywhere: an empty file is valid.
- Validation with messages pointing to line and key.
- `notify` with debounce on the file and the themes folder.
- Generated JSON schema (`schemars`) for editor autocomplete — optional.

## Acceptance criteria

- [ ] Starts with defaults when there is no config file.
- [x] Changing `font.size` and saving applies without restarting.
- [ ] A syntax error shows a notice with the line and keeps the previous config.

## Open questions

- Default theme name and brand palette.
