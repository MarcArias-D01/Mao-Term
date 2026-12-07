//! Color themes: built-in ones, plus the user's `<config dir>/themes/*.toml`.
//!
//! A theme file holds the same keys as a color palette:
//!
//! ```toml
//! name = "My Theme"          # optional, defaults to the file name
//! background = "#1a1b26"
//! foreground = "#c0caf5"
//! cursor = "#c0caf5"
//! selection = "#283457"
//! ansi = ["#15161e", …16 colors…]
//! ```

use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::{Rgb, ThemeConfig, config_dir};

/// Name of the default theme.
pub const DEFAULT_THEME: &str = "Mao Dark";

#[derive(Debug, Clone, PartialEq)]
pub struct Theme {
    pub name: String,
    pub colors: ThemeConfig,
    /// Where it came from (`None` = built in).
    pub path: Option<PathBuf>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ThemeFile {
    name: Option<String>,
    background: Rgb,
    foreground: Rgb,
    cursor: Rgb,
    selection: Rgb,
    ansi: [Rgb; 16],
}

const BUILTIN: &[&str] = &[
    include_str!("../themes/mao-dark.toml"),
    include_str!("../themes/tokyo-night.toml"),
    include_str!("../themes/catppuccin-mocha.toml"),
    include_str!("../themes/dracula.toml"),
    include_str!("../themes/nord.toml"),
    include_str!("../themes/gruvbox-dark.toml"),
    include_str!("../themes/one-dark.toml"),
    include_str!("../themes/rose-pine.toml"),
    include_str!("../themes/solarized-dark.toml"),
    include_str!("../themes/solarized-light.toml"),
    include_str!("../themes/github-light.toml"),
];

/// Parses a theme file; `fallback_name` is used when it has no `name`.
pub fn parse(text: &str, fallback_name: &str) -> Result<Theme, toml::de::Error> {
    let f: ThemeFile = toml::from_str(text)?;
    Ok(Theme {
        name: f.name.unwrap_or_else(|| fallback_name.to_owned()),
        colors: ThemeConfig {
            background: f.background,
            foreground: f.foreground,
            cursor: f.cursor,
            selection: f.selection,
            ansi: f.ansi,
        },
        path: None,
    })
}

pub fn builtin() -> Vec<Theme> {
    BUILTIN
        .iter()
        .filter_map(|text| {
            parse(text, "")
                .map_err(|e| tracing::error!("built-in theme is invalid: {e}"))
                .ok()
        })
        .collect()
}

/// Folder for user themes.
pub fn themes_dir() -> Option<PathBuf> {
    config_dir().map(|d| d.join("themes"))
}

/// Themes found in `dir` (invalid files are skipped with a warning).
pub fn load_dir(dir: &Path) -> Vec<Theme> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<Theme> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "toml"))
        .filter_map(|path| {
            let stem = path.file_stem()?.to_string_lossy().into_owned();
            let text = std::fs::read_to_string(&path).ok()?;
            match parse(&text, &stem) {
                Ok(mut t) => {
                    t.path = Some(path);
                    Some(t)
                }
                Err(e) => {
                    tracing::warn!("invalid theme {}: {e}", path.display());
                    None
                }
            }
        })
        .collect();
    out.sort_by_key(|t| t.name.to_lowercase());
    out
}

/// Built-in themes followed by the user's (a user theme with a built-in's
/// name replaces it).
pub fn list() -> Vec<Theme> {
    let mut all = builtin();
    for t in themes_dir().map(|d| load_dir(&d)).unwrap_or_default() {
        match all.iter_mut().find(|b| same_name(&b.name, &t.name)) {
            Some(slot) => *slot = t,
            None => all.push(t),
        }
    }
    all
}

/// Looks a theme up by name, ignoring case, spaces, dashes and underscores.
pub fn find(name: &str) -> Option<Theme> {
    list().into_iter().find(|t| same_name(&t.name, name))
}

fn same_name(a: &str, b: &str) -> bool {
    let norm = |s: &str| {
        s.chars()
            .filter(|c| !matches!(c, ' ' | '-' | '_'))
            .flat_map(char::to_lowercase)
            .collect::<String>()
    };
    norm(a) == norm(b)
}

/// Names of the 16 ANSI colors, in order (comments of a written theme).
const ANSI_NAMES: [&str; 16] = [
    "black",
    "red",
    "green",
    "yellow",
    "blue",
    "magenta",
    "cyan",
    "white",
    "bright black",
    "bright red",
    "bright green",
    "bright yellow",
    "bright blue",
    "bright magenta",
    "bright cyan",
    "bright white",
];

/// The text of a theme file named `name` with `colors`, commented for editing.
pub fn to_toml(name: &str, colors: &ThemeConfig) -> String {
    use std::fmt::Write;
    let mut out = String::from(
        "# Mao-Term theme. Save (Ctrl+S) to see the changes live.\n\
         # Colors are \"#rrggbb\". `name` is how config.toml refers to it (theme = \"…\").\n",
    );
    let _ = writeln!(out, "name = {}", toml::Value::String(name.to_owned()));
    let _ = writeln!(out, "background = \"{}\"", colors.background);
    let _ = writeln!(out, "foreground = \"{}\"", colors.foreground);
    let _ = writeln!(out, "cursor = \"{}\"", colors.cursor);
    let _ = writeln!(out, "selection = \"{}\"", colors.selection);
    out.push_str("ansi = [\n");
    for (color, label) in colors.ansi.iter().zip(ANSI_NAMES) {
        let _ = writeln!(out, "    \"{color}\", # {label}");
    }
    out.push_str("]\n");
    out
}

/// File name stem for a theme name: lowercase letters/digits joined by `-`.
fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars().flat_map(char::to_lowercase) {
        if c.is_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-');
    if out.is_empty() {
        "theme".to_owned()
    } else if is_reserved_on_windows(out) {
        // `con.toml` is a device on Windows, not a file; the folder may sync.
        format!("{out}-theme")
    } else {
        out.to_owned()
    }
}

/// DOS device names Windows will not use as file names (any extension).
fn is_reserved_on_windows(stem: &str) -> bool {
    matches!(stem, "con" | "prn" | "aux" | "nul")
        || ["com", "lpt"].iter().any(|p| {
            stem.strip_prefix(p)
                .is_some_and(|n| matches!(n.as_bytes(), [b'1'..=b'9']))
        })
}

/// Writes a new theme `name` with `colors` into `dir` as `<slug>.toml`
/// (`-2`, `-3`… if taken; never overwrites). Refuses an empty name or one
/// that is already a theme (built-in or in `dir`).
pub fn create(dir: &Path, name: &str, colors: &ThemeConfig) -> std::io::Result<PathBuf> {
    use std::io::{Error, ErrorKind};
    let name = name.trim();
    if name.is_empty() {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            "the theme needs a name",
        ));
    }
    if builtin()
        .into_iter()
        .chain(load_dir(dir))
        .any(|t| same_name(&t.name, name))
    {
        return Err(Error::new(
            ErrorKind::AlreadyExists,
            format!("there is already a theme called \"{name}\""),
        ));
    }
    std::fs::create_dir_all(dir)?;
    let stem = slug(name);
    let text = to_toml(name, colors);
    for n in 1.. {
        let file = if n == 1 {
            format!("{stem}.toml")
        } else {
            format!("{stem}-{n}.toml")
        };
        let path = dir.join(file);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut f) => {
                std::io::Write::write_all(&mut f, text.as_bytes())?;
                return Ok(path);
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    unreachable!("invariant: some numbered file name is free")
}

/// Writes `theme = "<name>"` into the config file, keeping everything else.
pub fn save_choice(path: &Path, name: &str) -> std::io::Result<()> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => crate::CONFIG_TEMPLATE.to_owned(),
        Err(e) => return Err(e),
    };
    crate::write_atomic(path, &set_theme_line(&text, name))
}

/// Sets the top-level `theme` key in a TOML document's text.
fn set_theme_line(text: &str, name: &str) -> String {
    let line = format!(
        "theme = \"{}\"",
        name.replace('\\', "\\\\").replace('"', "\\\"")
    );
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    // Only top-level keys count: those before the first table header.
    let first_table = lines
        .iter()
        .position(|l| l.trim_start().starts_with('['))
        .unwrap_or(lines.len());
    let is_theme_key = |l: &str| {
        let t = l.trim_start();
        t.strip_prefix("theme")
            .is_some_and(|rest| rest.trim_start().starts_with('='))
    };
    if let Some(i) = lines[..first_table].iter().position(|l| is_theme_key(l)) {
        lines[i] = line;
    } else {
        // After the leading comments, before the first key or table.
        let at = lines[..first_table]
            .iter()
            .position(|l| {
                let t = l.trim();
                !t.is_empty() && !t.starts_with('#')
            })
            .unwrap_or(first_table);
        lines.insert(at, line);
        if at + 1 < lines.len() && !lines[at + 1].trim().is_empty() {
            lines.insert(at + 1, String::new());
        }
    }
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_a_theme_from_colors() {
        let dir = std::env::temp_dir().join(format!("mao-theme-create-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let colors = find_builtin("Dracula").colors;
        let path = create(&dir, "  Mi \"tema\" #1 ", &colors).unwrap();
        assert_eq!(path.file_name().unwrap(), "mi-tema-1.toml");
        let theme = load_dir(&dir).into_iter().next().unwrap();
        assert_eq!(theme.name, "Mi \"tema\" #1");
        assert_eq!(theme.colors, colors);
        // Same name again, or a built-in's: refused.
        assert!(create(&dir, "mi \"TEMA\" #1", &colors).is_err());
        assert!(create(&dir, "dracula", &colors).is_err());
        assert!(create(&dir, "  ", &colors).is_err());
        // A different name with the same file name: numbered, not overwritten.
        let other = create(&dir, "Mi tema 1", &colors).unwrap();
        assert_eq!(other.file_name().unwrap(), "mi-tema-1-2.toml");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn slug_avoids_windows_device_names() {
        assert_eq!(slug("Con"), "con-theme");
        assert_eq!(slug("NUL"), "nul-theme");
        assert_eq!(slug("com1"), "com1-theme");
        assert_eq!(slug("LPT9"), "lpt9-theme");
        assert_eq!(slug("com0"), "com0");
        assert_eq!(slug("com10"), "com10");
        assert_eq!(slug("console"), "console");
        assert_eq!(slug("Con Air"), "con-air");
    }

    fn find_builtin(name: &str) -> Theme {
        builtin().into_iter().find(|t| t.name == name).unwrap()
    }

    #[test]
    fn builtins_parse_and_default_matches() {
        let all = builtin();
        assert_eq!(all.len(), BUILTIN.len());
        assert_eq!(all[0].name, DEFAULT_THEME);
        assert_eq!(all[0].colors, ThemeConfig::default());
    }

    #[test]
    fn find_ignores_case_and_separators() {
        assert_eq!(
            find("tokyo-night").map(|t| t.name).as_deref(),
            Some("Tokyo Night")
        );
        assert_eq!(
            find("CATPPUCCIN_mocha").map(|t| t.name).as_deref(),
            Some("Catppuccin Mocha")
        );
        assert!(find("no such theme").is_none());
    }

    #[test]
    fn user_dir_themes_load() {
        let dir = std::env::temp_dir().join(format!("mao-themes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mao = include_str!("../themes/mao-dark.toml").replace("name = \"Mao Dark\"\n", "");
        std::fs::write(dir.join("mine.toml"), mao).unwrap();
        std::fs::write(dir.join("broken.toml"), "background = 3").unwrap();
        let themes = load_dir(&dir);
        assert_eq!(themes.len(), 1);
        assert_eq!(themes[0].name, "mine");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn theme_line_is_set_at_top_level() {
        let text = "# comment\n\n[font]\nsize = 12.0\n";
        assert_eq!(
            set_theme_line(text, "Nord"),
            "# comment\n\ntheme = \"Nord\"\n\n[font]\nsize = 12.0\n"
        );
        let text = "theme = \"Old\"\n[font]\ntheme_like = 1\n";
        assert_eq!(
            set_theme_line(text, "Nord"),
            "theme = \"Nord\"\n[font]\ntheme_like = 1\n"
        );
        // A commented example stays; the key goes before the tables.
        let text = "# theme = \"x\"\n[colors]\n";
        assert_eq!(
            set_theme_line(text, "Nord"),
            "# theme = \"x\"\ntheme = \"Nord\"\n\n[colors]\n"
        );
    }
}
