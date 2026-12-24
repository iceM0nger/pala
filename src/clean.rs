//! Housekeeping, like arch-update does after an update: orphan packages,
//! unused Flatpak runtimes, and old or uninstalled packages in pacman's
//! cache. Every removal is shown first and asked for.
use crate::conf::PacConf;
use crate::theme::theme;
use crate::vercmp::vercmp;
use anyhow::Result;
use comfy_table::Cell;
use console::style;
use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Stdio;

#[derive(Debug, Clone, PartialEq)]
pub struct Cached {
    pub path: PathBuf,
    pub name: String,
    pub version: String,
    pub size: u64,
    pub installed: bool,
}

/// `bluedevil-1:6.8.1-1.1-x86_64_v4.pkg.tar.zst` -> (`bluedevil`, `1:6.8.1-1.1`)
pub fn split_file(file: &str) -> Option<(String, String)> {
    let (stem, _) = file.split_once(".pkg.tar")?;
    let parts: Vec<&str> = stem.rsplitn(4, '-').collect();
    (parts.len() == 4).then(|| (parts[3].to_string(), format!("{}-{}", parts[2], parts[1])))
}

/// Cache files to remove: every version of a package that is not installed,
/// and versions older than the installed one beyond the `keep` newest.
pub fn stale_cache(
    files: Vec<(PathBuf, u64)>,
    installed: &HashMap<String, String>,
    keep: usize,
) -> Vec<Cached> {
    let mut by_name: HashMap<String, Vec<Cached>> = HashMap::new();
    for (path, size) in files {
        let Some(file) = path.file_name().map(|f| f.to_string_lossy().into_owned()) else {
            continue;
        };
        if file.ends_with(".sig") || file.ends_with(".part") {
            continue;
        }
        let Some((name, version)) = split_file(&file) else {
            continue;
        };
        by_name.entry(name.clone()).or_default().push(Cached {
            path,
            installed: installed.contains_key(&name),
            name,
            version,
            size,
        });
    }
    let mut out = Vec::new();
    for (name, mut list) in by_name {
        match installed.get(&name) {
            None => out.extend(list),
            Some(current) => {
                list.sort_by(|a, b| vercmp(&b.version, &a.version));
                let older = list
                    .into_iter()
                    .filter(|c| vercmp(&c.version, current) == Ordering::Less);
                out.extend(older.skip(keep));
            }
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name).then(vercmp(&a.version, &b.version)));
    out
}

fn cache_files(conf: &PacConf) -> Vec<(PathBuf, u64)> {
    let mut files = Vec::new();
    for dir in &conf.cache_dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for e in entries.flatten() {
            let path = e.path();
            if path.to_string_lossy().contains(".pkg.tar") && path.is_file() {
                let mut size = e.metadata().map(|m| m.len()).unwrap_or(0);
                let sig = PathBuf::from(format!("{}.sig", path.display()));
                size += std::fs::metadata(&sig).map(|m| m.len()).unwrap_or(0);
                files.push((path, size));
            }
        }
    }
    files
}

/// Installed as dependencies and needed by nothing now: `pacman -Qdtq`.
pub fn orphans() -> Vec<String> {
    crate::pacman::command()
        .args(["-Qdtq"])
        .stderr(Stdio::null())
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// What else `pacman -Rns <orphans>` takes along: packages only the orphans
/// needed. From pacman's own plan, empty when it cannot be made.
fn taken_along(orphans: &[String]) -> Vec<String> {
    let mut args: Vec<String> = ["-Rs", "--print", "--print-format", "%n", "--"]
        .map(String::from)
        .into();
    args.extend(orphans.iter().cloned());
    crate::pacman::capture(&args)
        .map(|out| not_listed(&out, orphans))
        .unwrap_or_default()
}

fn not_listed(printed: &str, orphans: &[String]) -> Vec<String> {
    let mut out: Vec<String> = printed
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|n| !n.is_empty() && !orphans.contains(n))
        .collect();
    out.sort();
    out.dedup();
    out
}

fn title(text: &str, detail: String) {
    println!(
        "\n{} {} {}",
        style("::").blue().bold(),
        style(text).bold(),
        style(detail).dim()
    );
}

/// Orphans, unused Flatpak runtimes and the cache. Returns the orphans the
/// caller should remove (with its own plan and question), if asked to.
/// `interactive`: ask before each removal; `auto`: remove without asking
/// (`pala clean -y`); neither: only list.
pub fn run(conf: &PacConf, interactive: bool, auto: bool, verbose: bool) -> Result<Vec<String>> {
    let s = crate::settings::settings();
    let yes = |q: &str| -> Result<bool> { Ok(auto || (interactive && crate::ui::confirm(q)?)) };
    let mut remove_orphans = Vec::new();
    let mut found_any = false;

    let orphans = orphans();
    if !orphans.is_empty() {
        found_any = true;
        let installed = crate::pacman::installed_versions().unwrap_or_default();
        title(
            &format!("Orphan packages ({})", orphans.len()),
            "installed as dependencies, needed by nothing now".into(),
        );
        let list = |names: &[String]| {
            for n in names {
                println!(
                    "   {} {}",
                    theme().name.paint(n, true),
                    theme()
                        .old_version
                        .paint(installed.get(n).map_or("", |v| v.as_str()), false)
                );
            }
        };
        list(&orphans);
        let along = taken_along(&orphans);
        if !along.is_empty() {
            println!(
                "   {}",
                style(format!("and {} only they need:", along.len())).dim()
            );
            list(&along);
        }
        let question = match orphans.len() + along.len() {
            1 => "Remove it (pacman -Rns)?".to_string(),
            n => format!("Remove these {n} packages (pacman -Rns)?"),
        };
        if yes(&question)? {
            remove_orphans = orphans;
        }
    }

    if crate::flatpak::enabled() {
        let unused = crate::flatpak::unused();
        if !unused.is_empty() {
            found_any = true;
            title(
                &format!("Unused Flatpak runtimes ({})", unused.len()),
                "no installed app uses them".into(),
            );
            for u in &unused {
                println!("   {}", theme().name.paint(u, true));
            }
            if yes("Remove them?")? {
                let sp = crate::ui::spinner("Removing unused Flatpak runtimes...");
                let r = crate::flatpak::remove_unused();
                sp.finish_and_clear();
                match r {
                    Ok(()) => println!(
                        "{} {}",
                        style("✔").green().bold(),
                        style(format!("Removed {} Flatpak runtimes", unused.len())).green()
                    ),
                    Err(e) => crate::ui::warn(format!("{e:#}")),
                }
            }
        }
    }

    let installed = crate::pacman::installed_versions().unwrap_or_default();
    let stale = stale_cache(cache_files(conf), &installed, s.cache_keep);
    if !stale.is_empty() {
        found_any = true;
        let total: u64 = stale.iter().map(|c| c.size).sum();
        title(
            &format!(
                "Package cache ({} files, {})",
                stale.len(),
                crate::ui::bytes(total)
            ),
            format!(
                "uninstalled packages, and versions older than the installed one beyond the {} newest",
                s.cache_keep
            ),
        );
        let th = theme();
        let mut t = crate::ui::new_table(&["Package", "Version", "Why", "Size"]);
        for c in &stale {
            t.add_row(vec![
                th.name.cell(Cell::new(&c.name)),
                th.old_version.cell(Cell::new(&c.version)),
                Cell::new(if c.installed {
                    "old version"
                } else {
                    "not installed"
                }),
                th.size.cell(Cell::new(crate::ui::bytes(c.size))),
            ]);
        }
        println!("{t}");
        if yes("Remove them from the cache?")? {
            let mut freed = 0;
            let mut failed = 0;
            for c in &stale {
                let sig = PathBuf::from(format!("{}.sig", c.path.display()));
                if std::fs::remove_file(&c.path).is_ok() {
                    let _ = std::fs::remove_file(sig);
                    freed += c.size;
                } else {
                    failed += 1;
                }
            }
            println!(
                "{} {}",
                style("✔").green().bold(),
                style(format!("Freed {}", crate::ui::bytes(freed))).green()
            );
            if failed > 0 {
                crate::ui::warn(format!("{failed} files could not be removed"));
            }
        }
    }

    if !found_any && verbose {
        println!(
            "{} No orphans, no unused Flatpak runtimes, nothing old in the cache.",
            style("::").blue().bold()
        );
    }
    Ok(remove_orphans)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_what_goes_with_the_orphans() {
        let orphans = vec!["extra-cmake-modules".to_string(), "vulkan-headers".into()];
        let printed = "vulkan-headers\nextra-cmake-modules\nrhash\ncmake\ncppdap\n";
        assert_eq!(
            not_listed(printed, &orphans),
            vec!["cmake", "cppdap", "rhash"]
        );
        assert!(not_listed("vulkan-headers\n", &orphans).is_empty());
    }

    #[test]
    fn splits_cache_file_names() {
        assert_eq!(
            split_file("bluedevil-1:6.8.1-1.1-x86_64_v4.pkg.tar.zst"),
            Some(("bluedevil".into(), "1:6.8.1-1.1".into()))
        );
        assert_eq!(
            split_file("breeze-gtk-6.8.1-1-any.pkg.tar.zst"),
            Some(("breeze-gtk".into(), "6.8.1-1".into()))
        );
        assert_eq!(split_file("README"), None);
    }

    #[test]
    fn picks_stale_cache_files() {
        let f = |n: &str| (PathBuf::from(format!("/c/{n}")), 10);
        let files = vec![
            f("kwin-6.8.1-1.1-x86_64_v4.pkg.tar.zst"),
            f("kwin-6.8.2-1.1-x86_64_v4.pkg.tar.zst"),
            f("kwin-6.8.3-1.1-x86_64_v4.pkg.tar.zst"),
            f("kwin-6.8.3-1.1-x86_64_v4.pkg.tar.zst.sig"),
            f("kwin-6.8.4-1.1-x86_64_v4.pkg.tar.zst"),
            f("protonplus-0.6.8-2-x86_64.pkg.tar.zst"),
            f("kwin-6.9.0-1.1-x86_64_v4.pkg.tar.zst.part"),
        ];
        let installed = HashMap::from([("kwin".to_string(), "6.8.3-1.1".to_string())]);
        let stale = stale_cache(files, &installed, 1);
        let got: Vec<(&str, &str, bool)> = stale
            .iter()
            .map(|c| (c.name.as_str(), c.version.as_str(), c.installed))
            .collect();
        // 6.8.3 installed, 6.8.4 newer (kept), 6.8.2 the one kept old version.
        assert_eq!(
            got,
            vec![
                ("kwin", "6.8.1-1.1", true),
                ("protonplus", "0.6.8-2", false)
            ]
        );
    }
}
