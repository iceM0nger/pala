//! `pala -Qu <package>...`: is this package outdated? Fresh, and without
//! root, so programs can ask it before showing "update available".
//!
//! `pacman -Qu` reads the system's sync databases, which only change on a
//! root `-Sy`: its answer can be days old. pala asks `checkupdates`
//! (pacman-contrib) instead, which refreshes a private copy of the
//! databases as your user, and the AUR for AUR packages.
//!
//! Output and exit status are pacman's: `name old -> new` per outdated
//! package (names only with `-q`), exit 0 when one is outdated, 1 when none
//! is. With no package named, `-Qu` goes straight to pacman as before.
use anyhow::Result;

/// `-Qu foo bar` (also `-Quq`, `--query --upgrades`): the packages, and
/// whether `q` was given. `None` for anything else.
pub fn args(raw: &[String]) -> Option<(Vec<String>, bool)> {
    let mut flags = String::new();
    let mut targets = Vec::new();
    for a in raw {
        match a.as_str() {
            "--query" => flags.push('Q'),
            "--upgrades" => flags.push('u'),
            "--quiet" => flags.push('q'),
            _ if a.starts_with("--") => return None,
            _ if a.starts_with('-') => flags.push_str(&a[1..]),
            _ => targets.push(a.clone()),
        }
    }
    let ok = !targets.is_empty()
        && flags.contains('Q')
        && flags.contains('u')
        && flags.chars().all(|c| "Quq".contains(c));
    ok.then(|| (targets, flags.contains('q')))
}

/// The installed version of each package: `None` when it is not installed.
fn installed(names: &[String]) -> Vec<(String, Option<String>)> {
    let out = crate::pacman::command()
        .arg("-Q")
        .args(names)
        .env("LC_ALL", "C")
        .stderr(std::process::Stdio::null())
        .output();
    let text = out
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    let versions: std::collections::HashMap<&str, &str> =
        text.lines().filter_map(|l| l.split_once(' ')).collect();
    names
        .iter()
        .map(|n| (n.clone(), versions.get(n.as_str()).map(|v| v.to_string())))
        .collect()
}

pub fn run(targets: &[String], quiet: bool) -> Result<()> {
    let have = installed(targets);
    let mut missing = false;
    for (n, v) in &have {
        if v.is_none() {
            eprintln!("error: package '{n}' was not found");
            missing = true;
        }
    }
    let wanted: Vec<&String> = have
        .iter()
        .filter(|(_, v)| v.is_some())
        .map(|(n, _)| n)
        .collect();
    let mut found: Vec<(String, String, String)> = Vec::new();
    if !wanted.is_empty() {
        let repo = crate::notify::repo_updates_raw();
        let repo = match repo {
            Ok(r) => r,
            Err(e) => {
                // No checkupdates: the system's databases, as pacman would.
                eprintln!("pala: {e:#}; answering from the last -Sy");
                let out = crate::pacman::command()
                    .arg("-Qu")
                    .args(wanted.iter().map(|s| s.as_str()))
                    .env("LC_ALL", "C")
                    .stderr(std::process::Stdio::null())
                    .output()?;
                crate::aur::parse_updates(&String::from_utf8_lossy(&out.stdout))
            }
        };
        found.extend(repo.into_iter().filter(|(n, _, _)| wanted.contains(&n)));
        let foreign: Vec<String> = crate::aur::foreign()
            .unwrap_or_default()
            .into_iter()
            .map(|(n, _)| n)
            .filter(|n| wanted.contains(&n))
            .collect();
        if !foreign.is_empty() && crate::aur::enabled() {
            match crate::aur::updates(&[]) {
                Ok(u) => found.extend(u.into_iter().filter(|(n, _, _)| foreign.contains(n))),
                Err(e) => eprintln!("pala: AUR check failed: {e:#}"),
            }
        }
    }
    // In the order asked.
    found.sort_by_key(|(n, _, _)| targets.iter().position(|t| t == n));
    found.dedup_by(|a, b| a.0 == b.0);
    for (n, old, new) in &found {
        if quiet {
            println!("{n}");
        } else {
            println!("{n} {old} -> {new}");
        }
    }
    std::process::exit(if found.is_empty() || missing { 1 } else { 0 });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_package_queries() {
        let v = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
        assert_eq!(args(&v("-Qu pala")), Some((v("pala"), false)));
        assert_eq!(
            args(&v("-Quq pala virshadmin")),
            Some((v("pala virshadmin"), true))
        );
        assert_eq!(
            args(&v("--query --upgrades pala")),
            Some((v("pala"), false))
        );
        assert_eq!(args(&v("-Q -u -q pala")), Some((v("pala"), true)));
        assert_eq!(args(&v("-Qu")), None); // all updates: pacman's
        assert_eq!(args(&v("-Qua")), None);
        assert_eq!(args(&v("-Qi pala")), None);
        assert_eq!(args(&v("-Qu --dbpath /x pala")), None);
    }
}
