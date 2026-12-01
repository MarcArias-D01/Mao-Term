//! `known_hosts` names: plain entries only (hashed ones can't be read back).

/// Host names (and non-default ports) in file order, without duplicates.
pub(crate) fn parse(text: &str) -> Vec<(String, Option<u16>)> {
    let mut out: Vec<(String, Option<u16>)> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // `@cert-authority` / `@revoked` lines describe keys, not hosts to visit.
        if line.starts_with('@') {
            continue;
        }
        let Some(field) = line.split_whitespace().next() else {
            continue;
        };
        for name in field.split(',') {
            if name.starts_with('|') || name.contains(['*', '?', '!']) || name.is_empty() {
                continue;
            }
            let entry = match name.strip_prefix('[').and_then(|r| r.split_once("]:")) {
                Some((host, port)) => (host.to_owned(), port.parse().ok().filter(|p| *p != 22)),
                None => (name.to_owned(), None),
            };
            if !out.iter().any(|(n, _)| n.eq_ignore_ascii_case(&entry.0)) {
                out.push(entry);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_bracketed_hashed_and_markers() {
        let text = "\
# comment
web1,10.0.0.5 ssh-ed25519 AAAA
|1|abc=|def= ssh-ed25519 AAAA
[db.lan]:2222 ssh-rsa AAAA
[git.lan]:22 ssh-rsa AAAA
*.corp ssh-rsa AAAA
@cert-authority *.lan ssh-rsa AAAA
WEB1 ssh-rsa AAAA
";
        assert_eq!(
            parse(text),
            vec![
                ("web1".to_owned(), None),
                ("10.0.0.5".to_owned(), None),
                ("db.lan".to_owned(), Some(2222)),
                ("git.lan".to_owned(), None),
            ]
        );
    }
}
