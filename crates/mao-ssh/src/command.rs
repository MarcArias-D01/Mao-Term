//! Reading an `ssh` command line: which host it connects to.

/// `ssh` options that take a value (`-p 22` or `-p22`), from `man ssh`.
const WITH_VALUE: &str = "BbcDEeFIiJLlmOoPpQRSWw";

/// The host an `ssh` command line connects to (`ssh -p 2222 root@web1 ls` →
/// `web1`), as typed: an alias or a name, without `user@` or `ssh://`.
/// `None` if the line is not an `ssh` call or names no host.
pub fn host_of_command(line: &str) -> Option<String> {
    let mut words = line.split_whitespace();
    let program = words.next()?;
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program);
    let name = name.strip_suffix(".exe").unwrap_or(name);
    if !name.eq_ignore_ascii_case("ssh") {
        return None;
    }
    let mut skip_next = false;
    for word in words {
        if skip_next {
            skip_next = false;
            continue;
        }
        if word == "--" {
            continue;
        }
        if let Some(flags) = word.strip_prefix('-') {
            // `-vp 22`: flags until one that takes a value; the rest of the
            // word is that value, or the next word is.
            for (i, c) in flags.char_indices() {
                if WITH_VALUE.contains(c) {
                    skip_next = i + c.len_utf8() == flags.len();
                    break;
                }
            }
            continue;
        }
        return Some(host_part(word));
    }
    None
}

/// `ssh://user@host:port` or `user@host` → `host`.
fn host_part(word: &str) -> String {
    let rest = word.strip_prefix("ssh://").unwrap_or(word);
    let rest = rest.rsplit_once('@').map_or(rest, |(_, h)| h);
    let rest = if word.starts_with("ssh://") {
        rest.split([':', '/']).next().unwrap_or(rest)
    } else {
        rest
    };
    rest.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_host() {
        assert_eq!(host_of_command("ssh web1").as_deref(), Some("web1"));
        assert_eq!(
            host_of_command("ssh -p 2222 -i ~/.ssh/k root@web1 uptime").as_deref(),
            Some("web1")
        );
        assert_eq!(host_of_command("ssh -vp22 -A db").as_deref(), Some("db"));
        assert_eq!(
            host_of_command("ssh -o StrictHostKeyChecking=no -J bastion box").as_deref(),
            Some("box")
        );
        assert_eq!(
            host_of_command("/usr/bin/ssh ssh://me@h.lan:2200").as_deref(),
            Some("h.lan")
        );
        assert_eq!(
            host_of_command(r"C:\Windows\System32\OpenSSH\ssh.exe web1").as_deref(),
            Some("web1")
        );
    }

    #[test]
    fn not_an_ssh_call() {
        assert_eq!(host_of_command("scp a web1:"), None);
        assert_eq!(host_of_command("ssh -V"), None);
        assert_eq!(host_of_command("ssh -p"), None);
        assert_eq!(host_of_command(""), None);
    }
}
