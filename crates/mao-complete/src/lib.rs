//! Autocomplete engine: inline suggestions from history and a completion menu
//! from command specs, paths, git branches and `PATH` executables.
//! See `docs/specs/input-autocomplete.md`.

pub mod git;
pub mod history;
pub mod paths;
pub mod spec;
pub mod tokenize;

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::Path;

pub use history::History;
pub use tokenize::{Quoting, Token};

use spec::{ArgKind, Spec};

const MAX_ITEMS: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ItemKind {
    Command,
    Subcommand,
    Option,
    Directory,
    File,
    Branch,
    Host,
}

/// An SSH host for completion (from `mao-ssh`, set by the app).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostHint {
    pub alias: String,
    /// e.g. `root@10.0.0.5:2222`.
    pub detail: String,
}

/// One completion candidate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// Replacement text for the token (already quoted if needed).
    pub insert: String,
    /// What the menu shows.
    pub label: String,
    pub detail: String,
    pub kind: ItemKind,
}

/// Candidates for the token being typed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Completions {
    /// Byte range of the line the chosen item replaces.
    pub range: Range<usize>,
    pub items: Vec<Item>,
}

impl Completions {
    /// Longest text all items start with (to extend the token on Tab).
    pub fn common_prefix(&self) -> Option<String> {
        let first = &self.items.first()?.insert;
        let mut len = first.len();
        for item in &self.items[1..] {
            len = first
                .char_indices()
                .zip(item.insert.chars())
                .take_while(|((_, a), b)| a == b)
                .last()
                .map_or(0, |((i, a), _)| (i + a.len_utf8()).min(len));
        }
        Some(first[..len].to_owned())
    }
}

/// Everything the engine needs about the line being edited.
#[derive(Debug, Clone, Copy)]
pub struct Request<'a> {
    pub line: &'a str,
    pub cursor: usize,
    pub cwd: Option<&'a Path>,
    pub quoting: Quoting,
    /// Offer this machine's files (not when the shell runs on a server).
    pub paths: bool,
}

pub struct Engine {
    pub history: History,
    specs: Vec<Spec>,
    executables: Vec<String>,
    ssh_hosts: Vec<HostHint>,
}

impl Engine {
    pub fn new(history: History) -> Self {
        Self {
            history,
            specs: spec::builtin(),
            executables: Vec::new(),
            ssh_hosts: Vec::new(),
        }
    }

    /// Sets the `PATH` executables (scanned in the background).
    pub fn set_executables(&mut self, names: Vec<String>) {
        self.executables = names;
    }

    /// Sets the SSH hosts (loaded in the background from `~/.ssh`).
    pub fn set_ssh_hosts(&mut self, hosts: Vec<HostHint>) {
        self.ssh_hosts = hosts;
    }

    /// Ghost-text suggestion: what to append to `line` (from history).
    pub fn inline(&self, line: &str, cwd: Option<&Path>) -> Option<String> {
        self.history
            .suggest(line, cwd)
            .map(|full| full[line.len()..].to_owned())
    }

    /// Completion menu for the token under the caret.
    pub fn complete(&self, req: Request<'_>) -> Completions {
        let ctx = tokenize::command_at(req.line, req.cursor, req.quoting);
        let token = &ctx.current;
        let mut items = Vec::new();

        let looks_like_path =
            token.text.contains(['/', '\\']) || token.text.starts_with(['.', '~']);

        if ctx.previous.is_empty() {
            if looks_like_path {
                self.add_paths(&mut items, &token.text, req, false);
            } else {
                self.add_commands(&mut items, &token.text);
            }
        } else {
            let command = normalize_command(&ctx.previous[0].text);
            let spec = self.specs.iter().find(|s| s.matches(&command));
            match spec {
                Some(spec) => self.add_from_spec(&mut items, spec, &ctx.previous[1..], token, req),
                None => self.add_paths(&mut items, &token.text, req, false),
            }
        }

        items.truncate(MAX_ITEMS);
        Completions {
            range: token.range.clone(),
            items,
        }
    }

    fn add_commands(&self, items: &mut Vec<Item>, prefix: &str) {
        let used = self.history.command_words();
        let mut seen = HashSet::new();
        let mut cands: Vec<(u32, Item)> = Vec::new();
        for s in &self.specs {
            for name in std::iter::once(&s.name).chain(&s.aliases) {
                if paths::starts_with(name, prefix) && seen.insert(name.to_lowercase()) {
                    cands.push((
                        used.get(name.as_str()).copied().unwrap_or(0) + 1,
                        Item {
                            insert: name.clone(),
                            label: name.clone(),
                            detail: s.description.clone(),
                            kind: ItemKind::Command,
                        },
                    ));
                }
            }
        }
        for (word, count) in &used {
            if paths::starts_with(word, prefix) && seen.insert(word.to_lowercase()) {
                cands.push((
                    *count,
                    Item {
                        insert: (*word).to_owned(),
                        label: (*word).to_owned(),
                        detail: "history".into(),
                        kind: ItemKind::Command,
                    },
                ));
            }
        }
        // Executables only once something was typed: there are hundreds.
        if !prefix.is_empty() {
            for exe in &self.executables {
                if paths::starts_with(exe, prefix) && seen.insert(exe.to_lowercase()) {
                    cands.push((
                        0,
                        Item {
                            insert: exe.clone(),
                            label: exe.clone(),
                            detail: String::new(),
                            kind: ItemKind::Command,
                        },
                    ));
                }
            }
        }
        // Most used first, then alphabetical.
        cands.sort_by(|(ca, a), (cb, b)| {
            cb.cmp(ca)
                .then_with(|| a.label.to_lowercase().cmp(&b.label.to_lowercase()))
        });
        items.extend(cands.into_iter().map(|(_, i)| i));
    }

    fn add_from_spec(
        &self,
        items: &mut Vec<Item>,
        spec: &Spec,
        args: &[Token],
        token: &Token,
        req: Request<'_>,
    ) {
        // Walk subcommands; stop at the first positional argument. Values of
        // options that take one (`-p 2222`) are not positionals.
        let mut node = spec;
        let mut positionals = 0;
        let mut value_of: Option<ArgKind> = None;
        for t in args {
            if value_of.take().is_some() {
                continue;
            }
            if t.text.starts_with('-') {
                value_of = node.option_value(&t.text);
                continue;
            }
            match node.subcommand(&t.text) {
                Some(sub) if positionals == 0 => node = sub,
                _ => positionals += 1,
            }
        }
        let positional = positionals > 0;
        // The token is an option's value: complete that, nothing else.
        if let Some(kind) = value_of {
            self.add_args(items, kind, 0, token, req);
            return;
        }

        if token.text.starts_with('-') {
            for o in &node.options {
                for name in &o.names {
                    if name.starts_with(&token.text) {
                        items.push(Item {
                            insert: name.clone(),
                            label: name.clone(),
                            detail: o.description.clone(),
                            kind: ItemKind::Option,
                        });
                    }
                }
            }
            return;
        }

        if !positional {
            let mut subs: Vec<&Spec> = node
                .subcommands
                .iter()
                .filter(|s| s.name.starts_with(&token.text))
                .collect();
            subs.sort_by(|a, b| a.name.cmp(&b.name));
            items.extend(subs.into_iter().map(|s| Item {
                insert: s.name.clone(),
                label: s.name.clone(),
                detail: s.description.clone(),
                kind: ItemKind::Subcommand,
            }));
            if !node.subcommands.is_empty() && node.args == ArgKind::None {
                return;
            }
        }

        self.add_args(items, node.args, positionals, token, req);
    }

    /// Candidates for a positional argument of `kind` (`index` = how many
    /// positionals came before it).
    fn add_args(
        &self,
        items: &mut Vec<Item>,
        kind: ArgKind,
        index: usize,
        token: &Token,
        req: Request<'_>,
    ) {
        match kind {
            // After the host comes the remote command: nothing to offer.
            ArgKind::Host if index == 0 => self.add_hosts(items, &token.text, ""),
            ArgKind::Host => {}
            ArgKind::HostOrPath => {
                if !is_remote_path(&token.text) {
                    self.add_paths(items, &token.text, req, false);
                    if !token.text.contains(['/', '\\']) {
                        self.add_hosts(items, &token.text, ":");
                    }
                }
            }
            ArgKind::Branch => {
                if let Some(cwd) = req.cwd {
                    items.extend(
                        git::branches(cwd)
                            .into_iter()
                            .filter(|b| b.starts_with(&token.text))
                            .map(|b| Item {
                                insert: req.quoting.quote(&b),
                                label: b,
                                detail: "branch".into(),
                                kind: ItemKind::Branch,
                            }),
                    );
                }
                // `git checkout` also restores files.
                if items.is_empty() {
                    self.add_paths(items, &token.text, req, false);
                }
            }
            ArgKind::Dir => self.add_paths(items, &token.text, req, true),
            ArgKind::Path | ArgKind::Any => self.add_paths(items, &token.text, req, false),
            ArgKind::None => {}
        }
    }

    /// SSH hosts matching `token`, keeping a `user@` prefix; `suffix` is
    /// appended to the inserted text (`:` for scp/rsync).
    fn add_hosts(&self, items: &mut Vec<Item>, token: &str, suffix: &str) {
        let (user, prefix) = match token.rsplit_once('@') {
            Some((user, rest)) => (Some(user), rest),
            None => (None, token),
        };
        items.extend(
            self.ssh_hosts
                .iter()
                .filter(|h| paths::starts_with(&h.alias, prefix))
                .map(|h| {
                    let mut insert = String::new();
                    if let Some(user) = user {
                        insert.push_str(user);
                        insert.push('@');
                    }
                    insert.push_str(&h.alias);
                    insert.push_str(suffix);
                    Item {
                        insert,
                        label: h.alias.clone(),
                        detail: h.detail.clone(),
                        kind: ItemKind::Host,
                    }
                }),
        );
    }

    fn add_paths(&self, items: &mut Vec<Item>, token: &str, req: Request<'_>, dirs_only: bool) {
        if !req.paths {
            return;
        }
        items.extend(
            paths::complete(token, req.cwd, dirs_only)
                .into_iter()
                .map(|p| {
                    let insert = if p.insert.contains(char::is_whitespace)
                        || p.insert.contains(['\'', '"', '$', '`', '&', '(', ')'])
                    {
                        req.quoting.quote(&p.insert)
                    } else {
                        p.insert
                    };
                    Item {
                        insert,
                        label: if p.is_dir {
                            format!("{}{}", p.name, std::path::MAIN_SEPARATOR)
                        } else {
                            p.name
                        },
                        detail: String::new(),
                        kind: if p.is_dir {
                            ItemKind::Directory
                        } else {
                            ItemKind::File
                        },
                    }
                }),
        );
    }
}

/// `host:path` / `user@host:path` (not a Windows drive like `C:\x`).
fn is_remote_path(token: &str) -> bool {
    token
        .split_once(':')
        .is_some_and(|(host, _)| host.len() > 1 && !host.contains(['/', '\\']))
}

/// `C:\x\Git.EXE` → `git`.
fn normalize_command(word: &str) -> String {
    let name = word.rsplit(['/', '\\']).next().unwrap_or(word);
    let lower = name.to_lowercase();
    for ext in [".exe", ".cmd", ".bat", ".ps1", ".com"] {
        if let Some(stem) = lower.strip_suffix(ext) {
            return stem.to_owned();
        }
    }
    // Spec names are matched case-sensitively except for this normalization.
    if cfg!(windows) {
        lower
    } else {
        name.to_owned()
    }
}

/// Frequency of each command word in the history (exposed for tests and UI).
pub fn command_frequencies(history: &History) -> HashMap<String, u32> {
    history
        .command_words()
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine() -> Engine {
        Engine::new(History::default())
    }

    fn req(line: &str) -> Request<'_> {
        Request {
            line,
            cursor: line.len(),
            cwd: None,
            quoting: Quoting::Posix,
            paths: true,
        }
    }

    fn labels(c: &Completions) -> Vec<&str> {
        c.items.iter().map(|i| i.label.as_str()).collect()
    }

    #[test]
    fn git_subcommands() {
        let c = engine().complete(req("git ch"));
        assert_eq!(labels(&c), ["checkout", "cherry-pick"]);
        assert_eq!(c.range, 4..6);
        assert_eq!(c.common_prefix().as_deref(), Some("che"));
    }

    #[test]
    fn nested_subcommands_and_options() {
        let e = engine();
        assert_eq!(labels(&e.complete(req("docker compose u"))), ["up"]);
        assert!(labels(&e.complete(req("cargo build --r"))).contains(&"--release"));
        assert_eq!(labels(&e.complete(req("git stash p"))), ["pop"]);
    }

    #[test]
    fn commands_from_specs_and_history() {
        let mut e = engine();
        e.history.add("cargo run", None);
        e.history.add("cargo test", None);
        e.set_executables(vec!["cargo-watch".into(), "cat".into()]);
        let c = e.complete(req("ca"));
        // Used twice in history → first; then the rest alphabetically.
        assert_eq!(labels(&c)[0], "cargo");
        assert!(labels(&c).contains(&"cargo-watch"));
        assert!(labels(&c).contains(&"cat"));
    }

    #[test]
    fn inline_from_history() {
        let mut e = engine();
        e.history.add("git push origin main", None);
        assert_eq!(e.inline("git pu", None).as_deref(), Some("sh origin main"));
        assert_eq!(e.inline("ls", None), None);
    }

    fn ssh_engine() -> Engine {
        let mut e = engine();
        e.set_ssh_hosts(vec![
            HostHint {
                alias: "web1".into(),
                detail: "root@10.0.0.5".into(),
            },
            HostHint {
                alias: "db".into(),
                detail: "db.lan:2222".into(),
            },
        ]);
        e
    }

    fn inserts(c: &Completions) -> Vec<&str> {
        c.items.iter().map(|i| i.insert.as_str()).collect()
    }

    #[test]
    fn ssh_hosts() {
        let e = ssh_engine();
        assert_eq!(inserts(&e.complete(req("ssh we"))), ["web1"]);
        assert_eq!(inserts(&e.complete(req("ssh root@we"))), ["root@web1"]);
        assert_eq!(inserts(&e.complete(req("ssh -p 2222 d"))), ["db"]);
        assert_eq!(inserts(&e.complete(req("ssh -J w"))), ["web1"]);
        // After the host comes the remote command.
        assert!(e.complete(req("ssh web1 ")).items.is_empty());
        assert_eq!(inserts(&e.complete(req("sftp d"))), ["db"]);
    }

    #[test]
    fn no_local_paths_on_a_server() {
        let dir = std::env::temp_dir();
        let mut r = req("cat ");
        r.cwd = Some(&dir);
        r.paths = false;
        assert!(engine().complete(r).items.is_empty());
    }

    #[test]
    fn scp_hosts_and_remote_paths() {
        let e = ssh_engine();
        assert_eq!(inserts(&e.complete(req("scp file we"))), ["web1:"]);
        assert_eq!(inserts(&e.complete(req("rsync -av u@d"))), ["u@db:"]);
        assert!(e.complete(req("scp web1:/etc/")).items.is_empty());
        assert!(is_remote_path("web1:/x"));
        assert!(!is_remote_path("C:\\x"));
        assert!(!is_remote_path("./a:b"));
    }

    #[test]
    fn windows_exe_names_match_specs() {
        assert_eq!(
            normalize_command(r"C:\Program Files\Git\cmd\git.exe"),
            "git"
        );
    }

    #[test]
    fn common_prefix_handles_unicode() {
        let c = Completions {
            range: 0..0,
            items: ["ñandú", "ñandúes"]
                .iter()
                .map(|s| Item {
                    insert: (*s).into(),
                    label: (*s).into(),
                    detail: String::new(),
                    kind: ItemKind::File,
                })
                .collect(),
        };
        assert_eq!(c.common_prefix().as_deref(), Some("ñandú"));
    }
}
