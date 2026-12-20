//! Holding a package back safely. An upgrade pala holds back (another
//! package still needs the old version) must also hold the upgrades built
//! against the new one. Versioned dependencies make pacman refuse those,
//! but many packages name a library without a version: kwin depends on plain
//! `libdisplay-info`, so pacman would install the kwin built for the new
//! library next to the old one, and it would not start.
use std::collections::HashSet;

/// One package block of `pacman -Qi` / `-Sii`.
#[derive(Debug, Default, PartialEq)]
struct Info {
    name: String,
    provides: Vec<String>,
    required_by: Vec<String>,
}

fn parse_info(out: &str) -> Vec<Info> {
    let mut all: Vec<Info> = Vec::new();
    let mut key = String::new();
    for line in out.lines() {
        let value = if line.starts_with(' ') {
            line.trim() // a wrapped list goes on
        } else if let Some((k, v)) = line.split_once(" : ") {
            key = k.trim().to_string();
            v.trim()
        } else {
            key.clear();
            continue;
        };
        if key == "Name" {
            all.push(Info {
                name: value.to_string(),
                ..Info::default()
            });
            continue;
        }
        let Some(info) = all.last_mut() else { continue };
        let list = match key.as_str() {
            "Provides" => &mut info.provides,
            "Required By" => &mut info.required_by,
            _ => continue,
        };
        if value != "None" {
            list.extend(value.split_whitespace().map(str::to_string));
        }
    }
    all
}

/// Whether programs built for the new version cannot run with the old one,
/// or we cannot tell: a library version (`libx.so=3-64`) is gone, or the
/// package does not say which ones it has. audit 4.2.1 -> 4.2.2 keeps
/// `libaudit.so=1-64`, so what is built for either runs with both.
fn breaks_dependents(old: &[String], new: &[String]) -> bool {
    let mut sonames = old.iter().filter(|p| p.contains(".so=")).peekable();
    sonames.peek().is_none() || sonames.any(|p| !new.contains(p))
}

fn pick(
    held: &[String],
    local: &[Info],
    sync: &[Info],
    upgrades: &HashSet<&str>,
) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for name in held {
        let old = local.iter().find(|i| &i.name == name);
        let new = sync.iter().find(|i| &i.name == name);
        if let (Some(o), Some(n)) = (old, new)
            && !breaks_dependents(&o.provides, &n.provides)
        {
            continue;
        }
        let dependents = old
            .into_iter()
            .chain(sync.iter().filter(|i| &i.name == name))
            .flat_map(|i| &i.required_by);
        for d in dependents {
            if upgrades.contains(d.as_str())
                && !held.contains(d)
                && !out.iter().any(|(x, _)| x == d)
            {
                out.push((d.clone(), name.clone()));
            }
        }
    }
    out
}

/// The planned `upgrades` that have to wait with `held`, each with the held
/// package it depends on.
pub fn dependents(held: &[String], upgrades: &HashSet<&str>) -> Vec<(String, String)> {
    if held.is_empty() || upgrades.is_empty() {
        return Vec::new();
    }
    let query = |op: &str| {
        let mut args = vec![op.to_string(), "--".to_string()];
        args.extend(held.iter().cloned());
        parse_info(&crate::pacman::capture_lenient(&args))
    };
    pick(held, &query("-Qi"), &query("-Sii"), upgrades)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOCAL: &str = "Name            : libdisplay-info
Version         : 0.3.0-1.1
Provides        : libdisplay-info.so=3-64
Required By     : kinfocenter  kwin
                  mpv  wlroots0.19
Description     : a : b

Name            : audit
Provides        : libaudit.so=1-64
Required By     : pam

Name            : kwin
Provides        : None
Required By     : plasma-workspace
";
    const SYNC: &str = "Repository      : extra
Name            : libdisplay-info
Provides        : libdisplay-info.so=4-64
Required By     : kwin  newcomer

Name            : audit
Provides        : libaudit.so=1-64
Required By     : pam

Name            : kwin
Provides        : None
Required By     : plasma-workspace
";

    #[test]
    fn parses_info_blocks() {
        let i = parse_info(LOCAL);
        assert_eq!(i.len(), 3);
        assert_eq!(
            i[0].required_by,
            ["kinfocenter", "kwin", "mpv", "wlroots0.19"]
        );
        assert!(i[2].provides.is_empty());
    }

    #[test]
    fn holds_what_is_built_for_the_held_library() {
        let (local, sync) = (parse_info(LOCAL), parse_info(SYNC));
        let up: HashSet<&str> = ["kwin", "newcomer", "pam", "plasma-workspace", "neovim"].into();
        let held = |n: &str| pick(&[n.to_string()], &local, &sync, &up);
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(
            held("libdisplay-info"),
            [
                pair("kwin", "libdisplay-info"),
                pair("newcomer", "libdisplay-info")
            ]
        );
        // same library version: both builds run
        assert!(held("audit").is_empty());
        // no library versions listed: can't tell, so wait
        assert_eq!(held("kwin"), [pair("plasma-workspace", "kwin")]);
    }
}
