//! `pala why <package>`: who pulls a package in, or would. Reads the
//! installed system (`pacman -Qi`), the sync databases (`pacman -Sii`, which
//! also covers packages that are not installed yet) and the AUR, whose
//! PKGBUILDs list make and check dependencies the repos know nothing about.
use crate::{aur, pacman, ui};
use anyhow::Result;
use console::style;
use std::collections::HashMap;

/// The value of `key` in the first package block of `pacman -Qi` / `-Sii`
/// output; lines that wrap are joined with a space.
fn field(out: &str, key: &str) -> Option<String> {
    let mut found = false;
    let mut value = String::new();
    for line in out.lines() {
        if found {
            if line.starts_with(' ') {
                value.push(' ');
                value.push_str(line.trim());
                continue;
            }
            break;
        }
        if let Some((k, v)) = line.split_once(':')
            && k.trim() == key
        {
            found = true;
            value = v.trim().to_string();
        }
    }
    found.then_some(value)
}

/// A pacman list field as names; `None` means no names.
fn names(value: Option<String>) -> Vec<String> {
    match value {
        Some(s) if s != "None" => s.split_whitespace().map(str::to_string).collect(),
        _ => Vec::new(),
    }
}

fn query(args: &[&str]) -> Option<String> {
    let out = pacman::command().args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn show(label: &str, list: &[String], none: &str) {
    if list.is_empty() {
        println!("   {label:<16}{}", style(none).dim());
    } else {
        println!("   {label:<16}{}", list.join(" "));
    }
}

pub fn run(packages: &[String]) -> Result<()> {
    let installed = pacman::installed_versions()?;
    let sync = pacman::sync_versions();
    // Installed packages that no repo has: the AUR ones. The AUR lists what
    // their current PKGBUILD needs, which is what an update would install.
    let mut foreign: Vec<String> = Vec::new();
    if aur::enabled() {
        foreign = installed
            .keys()
            .filter(|n| !sync.contains_key(n.as_str()))
            .cloned()
            .collect();
        foreign.sort();
    }
    let aur_info = if foreign.is_empty() {
        None
    } else {
        match aur::info(&foreign) {
            Ok(m) => Some(m),
            Err(e) => {
                ui::warn(format!("AUR: {e:#}"));
                None
            }
        }
    };
    for (i, name) in packages.iter().enumerate() {
        if i > 0 {
            println!();
        }
        explain(name, &installed, &sync, aur_info.as_ref());
    }
    Ok(())
}

fn explain(
    name: &str,
    installed: &HashMap<String, String>,
    sync: &HashMap<String, (String, String)>,
    aur_info: Option<&HashMap<String, aur::Pkg>>,
) {
    let mark = style("::").blue().bold();
    if let Some(version) = installed.get(name) {
        println!(
            "{mark} {} {}",
            style(name).bold(),
            style(format!("{version} is installed")).green()
        );
        let info = query(&["-Qi", "--", name]).unwrap_or_default();
        let reason = field(&info, "Install Reason").unwrap_or_default();
        println!("   {:<16}{reason}", "Reason");
        show(
            "Required by",
            &names(field(&info, "Required By")),
            "nothing (an orphan if installed as a dependency)",
        );
        show(
            "Optional for",
            &names(field(&info, "Optional For")),
            "nothing",
        );
    } else if let Some((repo, version)) = sync.get(name) {
        println!(
            "{mark} {} {}",
            style(name).bold(),
            style(format!("is not installed ({repo} {version})")).yellow()
        );
        let info = query(&["-Sii", "--", name]).unwrap_or_default();
        println!(
            "   {}",
            style("repo packages that need it (installed or not):").dim()
        );
        show(
            "Required by",
            &names(field(&info, "Required By")),
            "nothing",
        );
        show(
            "Optional for",
            &names(field(&info, "Optional For")),
            "nothing",
        );
    } else {
        println!(
            "{mark} {} {}",
            style(name).bold(),
            style("is not installed and not in the repos").yellow()
        );
    }
    let Some(map) = aur_info else {
        return;
    };
    let mut hits: Vec<(String, &str)> = Vec::new();
    for (pkg, p) in map {
        let kind = if p.depends.iter().any(|d| aur::dep_name(d) == name) {
            "runtime"
        } else if p.make_depends.iter().any(|d| aur::dep_name(d) == name) {
            "build only"
        } else if p.check_depends.iter().any(|d| aur::dep_name(d) == name) {
            "tests only"
        } else {
            continue;
        };
        hits.push((pkg.clone(), kind));
    }
    hits.sort();
    if hits.is_empty() {
        println!(
            "   {:<16}{}",
            "AUR",
            style("no installed AUR package lists it").dim()
        );
    } else {
        println!(
            "   {}",
            style("installed AUR packages whose PKGBUILD lists it:").dim()
        );
        for (pkg, kind) in hits {
            println!("   {:<16}{pkg} ({kind})", "");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // `\n\` would eat the indent of the wrapped line, so one literal.
    const INFO: &str = "Name            : nasm\nVersion         : 3.02-1.1\nRequired By     : cachyos-benchmarker  mini-benchmarker\n                  peda\nOptional For    : None\nInstall Reason  : Installed as a dependency for another package\n";

    #[test]
    fn reads_fields_and_wrapped_lines() {
        assert_eq!(
            names(field(INFO, "Required By")),
            vec!["cachyos-benchmarker", "mini-benchmarker", "peda"]
        );
        assert!(names(field(INFO, "Optional For")).is_empty());
        assert_eq!(
            field(INFO, "Install Reason").as_deref(),
            Some("Installed as a dependency for another package")
        );
        assert_eq!(field(INFO, "Nope"), None);
    }
}
