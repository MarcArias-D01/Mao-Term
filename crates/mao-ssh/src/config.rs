//! OpenSSH client config: tokenizing, `Include`, and resolving the few keys
//! the SSH panel shows (`HostName`, `User`, `Port`) the way `ssh` does.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::{Host, Origin};

/// `ssh` gives up on deeper `Include` nesting too.
const MAX_INCLUDE_DEPTH: usize = 16;

/// One `Keyword args…` line, with where it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Line {
    /// Lowercased keyword.
    pub keyword: String,
    pub args: Vec<String>,
    pub file: PathBuf,
    /// 1-based.
    pub line: usize,
}

/// Splits `Keyword value`, `Keyword=value` or `Keyword = "quoted value"`.
fn tokenize(raw: &str) -> Option<(String, Vec<String>)> {
    let s = raw.trim();
    if s.is_empty() || s.starts_with('#') {
        return None;
    }
    let end = s.find(|c: char| c.is_whitespace() || c == '=')?;
    let keyword = s[..end].to_ascii_lowercase();
    let mut rest = s[end..].trim_start();
    if let Some(r) = rest.strip_prefix('=') {
        rest = r.trim_start();
    }
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut in_arg = false;
    for c in rest.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                in_arg = true;
            }
            c if c.is_whitespace() && !quoted => {
                if in_arg {
                    args.push(std::mem::take(&mut cur));
                    in_arg = false;
                }
            }
            // A comment after the value (outside quotes) ends the line.
            '#' if !quoted && !in_arg => break,
            c => {
                cur.push(c);
                in_arg = true;
            }
        }
    }
    if in_arg {
        args.push(cur);
    }
    Some((keyword, args))
}

pub(crate) fn parse(text: &str, file: &Path) -> Vec<Line> {
    text.lines()
        .enumerate()
        .filter_map(|(i, raw)| {
            tokenize(raw).map(|(keyword, args)| Line {
                keyword,
                args,
                file: file.to_owned(),
                line: i + 1,
            })
        })
        .collect()
}

/// All lines of `config` with `Include`s spliced in where they appear.
pub(crate) fn flatten(config: &Path, ssh_dir: &Path, home: &Path) -> Vec<Line> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    include(config, ssh_dir, home, 0, &mut seen, &mut out);
    out
}

fn include(
    file: &Path,
    ssh_dir: &Path,
    home: &Path,
    depth: usize,
    seen: &mut HashSet<PathBuf>,
    out: &mut Vec<Line>,
) {
    if depth > MAX_INCLUDE_DEPTH || !seen.insert(file.to_owned()) {
        return;
    }
    let Some(text) = crate::read(file) else {
        return;
    };
    for line in parse(&text, file) {
        if line.keyword == "include" {
            for pattern in &line.args {
                for path in expand(pattern, ssh_dir, home) {
                    include(&path, ssh_dir, home, depth + 1, seen, out);
                }
            }
        } else {
            out.push(line);
        }
    }
}

/// `~/x` → home, relative → `~/.ssh/x`; `*`/`?` in the file name are globbed
/// (sorted, like `ssh`).
fn expand(pattern: &str, ssh_dir: &Path, home: &Path) -> Vec<PathBuf> {
    let path = if let Some(rest) = pattern.strip_prefix("~/") {
        home.join(rest)
    } else if Path::new(pattern).is_absolute() {
        PathBuf::from(pattern)
    } else {
        ssh_dir.join(pattern)
    };
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return vec![path];
    };
    if !name.contains(['*', '?']) {
        return vec![path];
    }
    let Some(dir) = path.parent() else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| !t.is_dir()))
        .filter(|e| e.file_name().to_str().is_some_and(|n| wildcard(name, n)))
        .map(|e| e.path())
        .collect();
    found.sort();
    found
}

/// `*` and `?` glob match (ASCII case-insensitive, as host patterns are).
fn wildcard(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let (mut pi, mut ti) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

/// Whether a `Host` line's patterns select `alias`: some pattern matches and
/// no negated (`!`) one does.
fn host_matches(patterns: &[String], alias: &str) -> bool {
    let mut hit = false;
    for p in patterns {
        if let Some(neg) = p.strip_prefix('!') {
            if wildcard(neg, alias) {
                return false;
            }
        } else if wildcard(p, alias) {
            hit = true;
        }
    }
    hit
}

/// A pattern that names one host (not a default for many).
fn is_alias(pattern: &str) -> bool {
    !pattern.is_empty() && !pattern.contains(['*', '?', '!'])
}

/// `HostName`, `User`, `Port` for `alias`: first value wins, as in `ssh`.
/// `Match` blocks can't be evaluated here and are skipped.
pub(crate) fn resolve_lines(
    lines: &[Line],
    alias: &str,
) -> (Option<String>, Option<String>, Option<u16>) {
    let (mut hostname, mut user, mut port) = (None, None, None);
    // Lines before the first `Host`/`Match` apply to every host.
    let mut active = true;
    for l in lines {
        match l.keyword.as_str() {
            "host" => active = host_matches(&l.args, alias),
            "match" => {
                active = l
                    .args
                    .first()
                    .is_some_and(|a| a.eq_ignore_ascii_case("all"))
            }
            _ if !active => {}
            "hostname" if hostname.is_none() => {
                hostname = l.args.first().map(|h| h.replace("%h", alias));
            }
            "user" if user.is_none() => user = l.args.first().cloned(),
            "port" if port.is_none() => port = l.args.first().and_then(|p| p.parse().ok()),
            _ => {}
        }
    }
    (hostname, user, port)
}

/// Resolves `HostName`, `User`, `Port` for `alias` from a config file (and its
/// `Include`s), like `ssh -G` would for these keys.
pub fn resolve(
    config: &Path,
    ssh_dir: &Path,
    alias: &str,
) -> (Option<String>, Option<String>, Option<u16>) {
    let home = ssh_dir.parent().unwrap_or(ssh_dir);
    resolve_lines(&flatten(config, ssh_dir, home), alias)
}

/// One entry per alias named on a `Host` line, in file order.
pub(crate) fn hosts(lines: &[Line]) -> Vec<Host> {
    let mut out: Vec<Host> = Vec::new();
    for l in lines.iter().filter(|l| l.keyword == "host") {
        for alias in l.args.iter().filter(|a| is_alias(a)) {
            if out.iter().any(|h| h.alias.eq_ignore_ascii_case(alias)) {
                continue;
            }
            let (hostname, user, port) = resolve_lines(lines, alias);
            out.push(Host {
                alias: alias.clone(),
                hostname: hostname.filter(|h| h != alias),
                user,
                port,
                origin: Origin::Config {
                    file: l.file.clone(),
                    line: l.line,
                },
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str) -> Vec<Line> {
        parse(text, Path::new("config"))
    }

    #[test]
    fn tokenizer_forms() {
        assert_eq!(
            tokenize("  HostName=example.com"),
            Some(("hostname".into(), vec!["example.com".into()]))
        );
        assert_eq!(
            tokenize("IdentityFile \"C:\\Users\\Marc A\\.ssh\\id\" # mine"),
            Some((
                "identityfile".into(),
                vec!["C:\\Users\\Marc A\\.ssh\\id".into()]
            ))
        );
        assert_eq!(
            tokenize("Host a b  c"),
            Some(("host".into(), vec!["a".into(), "b".into(), "c".into()]))
        );
        assert_eq!(tokenize("   # just a comment"), None);
        assert_eq!(tokenize(""), None);
    }

    #[test]
    fn first_value_wins_and_defaults_apply() {
        let l = lines(
            "\
User global
Host web1 web2
    HostName %h.example.com
    Port 2200
Host web1
    User root
    Port 9999
Host *
    User fallback
    Port 22
",
        );
        assert_eq!(
            resolve_lines(&l, "web1"),
            (
                Some("web1.example.com".into()),
                Some("global".into()),
                Some(2200)
            )
        );
        let hosts = hosts(&l);
        let names: Vec<&str> = hosts.iter().map(|h| h.alias.as_str()).collect();
        assert_eq!(names, ["web1", "web2"]);
        assert_eq!(hosts[1].target(), "global@web2.example.com:2200");
        assert_eq!(
            hosts[0].origin,
            Origin::Config {
                file: "config".into(),
                line: 2
            }
        );
    }

    #[test]
    fn wildcards_negation_and_match() {
        let l = lines(
            "\
Host *.lan !secret.lan
    User lanuser
Match host foo
    User nope
Host box.lan secret.lan
    HostName 192.168.1.%h
",
        );
        assert_eq!(resolve_lines(&l, "box.lan").1, Some("lanuser".into()));
        assert_eq!(resolve_lines(&l, "secret.lan").1, None);
        let names: Vec<String> = hosts(&l).into_iter().map(|h| h.alias).collect();
        assert_eq!(names, ["box.lan", "secret.lan"]);
    }

    #[test]
    fn wildcard_glob() {
        assert!(wildcard("*.lan", "Box.LAN"));
        assert!(wildcard("web?", "web1"));
        assert!(!wildcard("web?", "web10"));
        assert!(wildcard("*", ""));
        assert!(wildcard("a*b*c", "aXXbYc"));
        assert!(!wildcard("a*b", "ac"));
    }

    #[test]
    fn includes_are_spliced_globbed_and_cycle_safe() {
        let dir = std::env::temp_dir().join(format!("mao-ssh-inc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("conf.d")).unwrap();
        std::fs::write(
            dir.join("config"),
            "Include conf.d/*.conf\nHost main\n  User me\nInclude config\n",
        )
        .unwrap();
        std::fs::write(dir.join("conf.d/b.conf"), "Host bravo\n").unwrap();
        std::fs::write(dir.join("conf.d/a.conf"), "Host alpha\n  Port 2022\n").unwrap();
        std::fs::write(dir.join("conf.d/notes.txt"), "Host ignored\n").unwrap();
        let flat = flatten(&dir.join("config"), &dir, dir.parent().unwrap());
        let names: Vec<String> = hosts(&flat).into_iter().map(|h| h.alias).collect();
        assert_eq!(names, ["alpha", "bravo", "main"]);
        assert_eq!(
            resolve(&dir.join("config"), &dir, "alpha"),
            (None, None, Some(2022))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
