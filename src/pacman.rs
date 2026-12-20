//! Running pacman and parsing what it prints.
use anyhow::{Context, Result, bail};
use std::collections::HashMap;
use std::process::{Command, Stdio};

pub fn bin() -> String {
    std::env::var("PALA_PACMAN").unwrap_or_else(|_| "pacman".into())
}

pub fn command() -> Command {
    let mut c = Command::new(bin());
    c.env("LC_ALL", "C").stdin(Stdio::null());
    c
}

/// Run pacman, fail with its stderr if it exits non-zero.
pub fn capture(args: &[String]) -> Result<String> {
    Ok(run(args)?.0)
}

/// Like `capture`, but also returns pacman's `warning:` lines (prefix removed),
/// which pacman prints to stderr even when it succeeds.
pub fn run(args: &[String]) -> Result<(String, Vec<String>)> {
    let out = command()
        .args(args)
        .output()
        .with_context(|| format!("failed to run {}", bin()))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let msg = failure_message(&stderr, &stdout);
        if msg.is_empty() {
            bail!("pacman {} exited with {}", args.join(" "), out.status);
        }
        bail!("{msg}");
    }
    let warnings = String::from_utf8_lossy(&out.stderr)
        .lines()
        .filter_map(|l| l.trim().strip_prefix("warning: ").map(str::to_string))
        .collect();
    Ok((String::from_utf8_lossy(&out.stdout).into_owned(), warnings))
}

/// pacman's error, with the reasons it prints on stdout
/// (`:: unable to satisfy dependency 'x' required by y`).
pub fn failure_message(stderr: &str, stdout: &str) -> String {
    let mut lines: Vec<String> = stderr
        .lines()
        .map(|l| l.trim().trim_start_matches("error: ").to_string())
        .filter(|l| !l.is_empty())
        .collect();
    lines.extend(
        stdout
            .lines()
            .filter_map(|l| l.trim().strip_prefix(":: "))
            .map(|l| format!("  {l}")),
    );
    lines.join("\n")
}

/// Packages whose upgrade pacman refuses because it would break another
/// package, from a failed plan's error message.
pub fn parse_blockers(msg: &str) -> Vec<Notice> {
    let mut out: Vec<Notice> = Vec::new();
    for line in msg.lines() {
        let line = line.trim().trim_start_matches(":: ");
        let Some(rest) = line.strip_prefix("installing ") else {
            continue;
        };
        // audit (4.2.2-1.1) breaks dependency 'audit=4.2.1' required by lib32-audit
        let Some((name, rest)) = rest.split_once(" (") else {
            continue;
        };
        let Some((new, rest)) = rest.split_once(") breaks dependency '") else {
            continue;
        };
        let Some((dependency, required_by)) = rest.split_once("' required by ") else {
            continue;
        };
        if out
            .iter()
            .any(|n| matches!(n, Notice::Blocked { name: x, .. } if x == name))
        {
            continue;
        }
        out.push(Notice::Blocked {
            name: name.to_string(),
            new: new.to_string(),
            dependency: dependency.to_string(),
            required_by: required_by.trim().to_string(),
        });
    }
    out
}

/// Upgrades that need something this run cannot install (a package held
/// back, or one the mirror does not have yet): (package, dependency).
pub fn parse_unsatisfied(msg: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for line in msg.lines() {
        let line = line.trim().trim_start_matches(":: ");
        if let Some((dependency, name)) = line
            .strip_prefix("unable to satisfy dependency '")
            .and_then(|r| r.split_once("' required by "))
            && !out.iter().any(|(n, _)| n == name.trim())
        {
            out.push((name.trim().to_string(), dependency.to_string()));
        }
    }
    out
}

/// A pacman warning that pala understands.
#[derive(Debug, Clone, PartialEq)]
pub enum Notice {
    /// `spice: local (0.16.0-5.1) is newer than extra (0.16.0-5)`
    Newer {
        name: String,
        local: String,
        repo: String,
        repo_version: String,
    },
    /// `linux: ignoring package upgrade (6.12.1-1 => 6.12.10-1)` (IgnorePkg/IgnoreGroup)
    Ignored {
        name: String,
        old: String,
        new: String,
    },
    /// An upgrade pacman refuses because it would break another package:
    /// `installing audit (4.2.2-1.1) breaks dependency 'audit=4.2.1' required by lib32-audit`.
    /// pala holds it back and upgrades the rest.
    Blocked {
        name: String,
        new: String,
        dependency: String,
        required_by: String,
    },
    /// An upgrade that needs a package held back (`needs`), or one the repos
    /// do not have yet (`None`): held back as well.
    Waiting {
        name: String,
        dependency: String,
        needs: Option<String>,
    },
    /// `libplist-2.7.0-3.1 is up to date -- reinstalling` (or `-- skipping` with --needed)
    UpToDate {
        name: String,
        version: String,
        skipped: bool,
    },
    Other(String),
}

pub fn parse_warning(w: &str) -> Notice {
    let newer = || {
        let (name, rest) = w.split_once(": local (")?;
        let (local, rest) = rest.split_once(") is newer than ")?;
        let (repo, v) = rest.split_once(" (")?;
        Some(Notice::Newer {
            name: name.into(),
            local: local.into(),
            repo: repo.into(),
            repo_version: v.strip_suffix(')')?.into(),
        })
    };
    let ignored = || {
        let (name, rest) = w.split_once(": ignoring package upgrade (")?;
        let (old, new) = rest.strip_suffix(')')?.split_once(" => ")?;
        Some(Notice::Ignored {
            name: name.into(),
            old: old.into(),
            new: new.into(),
        })
    };
    let up_to_date = || {
        let (pkg, action) = w.split_once(" is up to date -- ")?;
        let skipped = match action.trim() {
            "skipping" => true,
            "reinstalling" => false,
            _ => return None,
        };
        // name-pkgver-pkgrel: the last two '-' fields are the version.
        let mut parts = pkg.rsplitn(3, '-');
        let (rel, ver, name) = (parts.next()?, parts.next()?, parts.next()?);
        Some(Notice::UpToDate {
            name: name.into(),
            version: format!("{ver}-{rel}"),
            skipped,
        })
    };
    newer()
        .or_else(ignored)
        .or_else(up_to_date)
        .unwrap_or_else(|| Notice::Other(w.to_string()))
}

/// Run pacman and keep whatever it printed, even on a non-zero exit
/// (e.g. `-Qi a b` where one is missing).
pub fn capture_lenient(args: &[String]) -> String {
    command()
        .args(args)
        .stderr(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

pub const PRINT_FORMAT: &str = "%n\t%v\t%r\t%s\t%l";

#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    pub name: String,
    pub version: String,
    pub repo: String,
    pub size: u64,
    pub location: String,
}

pub fn parse_print(out: &str) -> Vec<Target> {
    out.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            if f.len() < 2 || f[0].is_empty() {
                return None;
            }
            let get = |i: usize| f.get(i).map(|s| s.trim()).unwrap_or("");
            let repo = match get(2) {
                "" | "(null)" => String::new(),
                r => r.to_string(),
            };
            Some(Target {
                name: get(0).into(),
                version: get(1).into(),
                repo,
                size: get(3).parse().unwrap_or(0),
                location: get(4).into(),
            })
        })
        .collect()
}

pub fn installed_versions() -> Result<HashMap<String, String>> {
    let out = capture(&["-Q".to_string()])?;
    Ok(out
        .lines()
        .filter_map(|l| {
            l.split_once(' ')
                .map(|(n, v)| (n.to_string(), v.trim().to_string()))
        })
        .collect())
}

/// name -> (repo, version) for every sync package, first repo wins
/// (the same one pacman would use).
pub fn sync_versions() -> HashMap<String, (String, String)> {
    let mut map = HashMap::new();
    for line in capture_lenient(&["-Sl".to_string()]).lines() {
        let mut f = line.split_whitespace();
        if let (Some(repo), Some(name), Some(ver)) = (f.next(), f.next(), f.next()) {
            map.entry(name.to_string())
                .or_insert_with(|| (repo.to_string(), ver.to_string()));
        }
    }
    map
}

/// Package names in the given groups (`pacman -Sg`).
pub fn group_members(groups: &[String]) -> Vec<String> {
    if groups.is_empty() {
        return Vec::new();
    }
    let args = [vec!["-Sg".to_string(), "--".to_string()], groups.to_vec()].concat();
    capture_lenient(&args)
        .lines()
        .filter_map(|l| l.split_whitespace().nth(1).map(str::to_string))
        .collect()
}

/// pacman.conf-style glob: `*` and `?`.
pub fn glob_match(pattern: &str, text: &str) -> bool {
    fn m(p: &[u8], t: &[u8]) -> bool {
        match (p.first(), t.first()) {
            (None, None) => true,
            (Some(b'*'), _) => m(&p[1..], t) || (!t.is_empty() && m(p, &t[1..])),
            (Some(b'?'), Some(_)) => m(&p[1..], &t[1..]),
            (Some(a), Some(b)) if a == b => m(&p[1..], &t[1..]),
            _ => false,
        }
    }
    m(pattern.as_bytes(), text.as_bytes())
}

pub type Info = HashMap<String, String>;

/// Parse `pacman -Si/-Qi/-Qip` output into one map per package.
pub fn parse_info(out: &str) -> Vec<Info> {
    let mut blocks = Vec::new();
    let mut cur = Info::new();
    let mut last: Option<String> = None;
    for line in out.lines() {
        if line.trim().is_empty() {
            if !cur.is_empty() {
                blocks.push(std::mem::take(&mut cur));
            }
            last = None;
            continue;
        }
        if line.starts_with(' ') {
            if let Some(v) = last.as_ref().and_then(|k| cur.get_mut(k)) {
                v.push(' ');
                v.push_str(line.trim());
            }
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            let k = k.trim().to_string();
            cur.insert(k.clone(), v.trim().to_string());
            last = Some(k);
        }
    }
    if !cur.is_empty() {
        blocks.push(cur);
    }
    blocks
}

/// "12.34 MiB" -> bytes.
pub fn parse_size(s: &str) -> u64 {
    let mut it = s.split_whitespace();
    let n: f64 = it.next().and_then(|n| n.parse().ok()).unwrap_or(0.0);
    let mult = match it.next().unwrap_or("B") {
        "KiB" => 1024f64,
        "MiB" => 1024f64.powi(2),
        "GiB" => 1024f64.powi(3),
        "TiB" => 1024f64.powi(4),
        _ => 1.0,
    };
    (n * mult).round().max(0.0) as u64
}

/// name -> installed size, from a `-Si/-Qi/-Qip` call.
pub fn installed_sizes(args: Vec<String>) -> HashMap<String, u64> {
    parse_info(&capture_lenient(&args))
        .into_iter()
        .filter_map(|b| {
            let name = b.get("Name")?.clone();
            let size = parse_size(b.get("Installed Size")?);
            Some((name, size))
        })
        .collect()
}

pub fn is_remote(location: &str) -> bool {
    ["http://", "https://", "ftp://"]
        .iter()
        .any(|p| location.starts_with(p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_blockers() {
        let msg = "failed to prepare transaction (could not satisfy dependencies)\n  \
                   installing audit (4.2.2-1.1) breaks dependency 'audit=4.2.1' required by lib32-audit\n  \
                   unable to satisfy dependency 'libx.so=3' required by foo";
        assert_eq!(
            parse_blockers(msg),
            vec![Notice::Blocked {
                name: "audit".into(),
                new: "4.2.2-1.1".into(),
                dependency: "audit=4.2.1".into(),
                required_by: "lib32-audit".into(),
            }]
        );
        assert!(parse_blockers("some other error").is_empty());
        assert_eq!(
            parse_unsatisfied(msg),
            vec![("foo".to_string(), "libx.so=3".to_string())]
        );
    }

    #[test]
    fn failure_includes_reasons() {
        let msg = failure_message(
            "error: failed to prepare transaction (could not satisfy dependencies)\n",
            ":: unable to satisfy dependency 'libfoo.so=3-64' required by bar-git\n",
        );
        assert_eq!(
            msg,
            "failed to prepare transaction (could not satisfy dependencies)\n  unable to satisfy dependency 'libfoo.so=3-64' required by bar-git"
        );
    }

    #[test]
    fn print_lines() {
        let out = ":: There are 2 providers available for foo:\n\
                   bash\t5.2.037-1\tcore\t1912345\thttps://mirror/core/os/x86_64/bash-5.2.037-1-x86_64.pkg.tar.zst\n\
                   foo\t1.0-1\t\t100\t/tmp/foo-1.0-1-x86_64.pkg.tar.zst\n";
        let t = parse_print(out);
        assert_eq!(t.len(), 2);
        assert_eq!(t[0].name, "bash");
        assert_eq!(t[0].repo, "core");
        assert_eq!(t[0].size, 1912345);
        assert!(is_remote(&t[0].location));
        assert_eq!(t[1].repo, "");
        assert!(!is_remote(&t[1].location));
    }

    #[test]
    fn globs() {
        assert!(glob_match("linux*", "linux-cachyos"));
        assert!(glob_match("mesa", "mesa"));
        assert!(!glob_match("mesa", "mesa-utils"));
        assert!(glob_match("lib?2", "libx2"));
    }

    #[test]
    fn warnings() {
        assert_eq!(
            parse_warning("spice: local (0.16.0-5.1) is newer than extra (0.16.0-5)"),
            Notice::Newer {
                name: "spice".into(),
                local: "0.16.0-5.1".into(),
                repo: "extra".into(),
                repo_version: "0.16.0-5".into()
            }
        );
        assert_eq!(
            parse_warning("linux: ignoring package upgrade (6.12.1-1 => 6.12.10-1)"),
            Notice::Ignored {
                name: "linux".into(),
                old: "6.12.1-1".into(),
                new: "6.12.10-1".into()
            }
        );
        assert_eq!(
            parse_warning("libplist-2.7.0-3.1 is up to date -- reinstalling"),
            Notice::UpToDate {
                name: "libplist".into(),
                version: "2.7.0-3.1".into(),
                skipped: false
            }
        );
        assert_eq!(
            parse_warning("python-pydantic-settings-1:2.16.4-1 is up to date -- skipping"),
            Notice::UpToDate {
                name: "python-pydantic-settings".into(),
                version: "1:2.16.4-1".into(),
                skipped: true
            }
        );
        assert_eq!(
            parse_warning("something else"),
            Notice::Other("something else".into())
        );
    }

    #[test]
    fn info_blocks() {
        let out = "Repository      : core\nName            : bash\nVersion         : 5.2-1\n\
                   Optional Deps   : bash-completion: for tab completion\n                  \
                   other: thing\nInstalled Size  : 9.12 MiB\nBuild Date      : Mon 01 Jan 12:00:00\n\n\
                   Name            : zsh\nInstalled Size  : 512.00 KiB\n";
        let b = parse_info(out);
        assert_eq!(b.len(), 2);
        assert_eq!(b[0]["Name"], "bash");
        assert_eq!(b[0]["Build Date"], "Mon 01 Jan 12:00:00");
        assert!(b[0]["Optional Deps"].ends_with("other: thing"));
        assert_eq!(
            parse_size(&b[0]["Installed Size"]),
            (9.12 * 1048576.0f64).round() as u64
        );
        assert_eq!(parse_size(&b[1]["Installed Size"]), 524288);
    }
}
