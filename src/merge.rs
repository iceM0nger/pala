//! Merging .pacnew / .pacsave files, carefully: a backup before anything
//! changes, a red help box (what each key does, which files you changed,
//! what to press, how to restore), then pacdiff.
use anyhow::{Context, Result, bail};
use console::{measure_text_width, style};
use std::path::{Path, PathBuf};

pub const HELP: &str = "/usr/share/doc/pala/MERGING.md";
/// Backups kept; older ones are removed.
const KEEP: usize = 20;

pub fn backup_dir() -> PathBuf {
    crate::history::dir().join("backups")
}

/// The file in use that a .pacnew / .pacsave belongs to.
pub fn live_file(f: &Path) -> PathBuf {
    f.with_extension("")
}

fn is_pacsave(f: &Path) -> bool {
    f.extension().is_some_and(|x| x == "pacsave")
}

/// Save every file involved (yours and the new/saved copy) before anything
/// is changed. Restore with `tar -xzf <backup> -C /`.
pub fn backup(files: &[PathBuf]) -> Result<PathBuf> {
    let mut rel: Vec<String> = Vec::new();
    for f in files {
        for p in [f.clone(), live_file(f)] {
            if p.exists() {
                let r = p.to_string_lossy().trim_start_matches('/').to_string();
                if !rel.contains(&r) {
                    rel.push(r);
                }
            }
        }
    }
    if rel.is_empty() {
        bail!("nothing to back up");
    }
    let dir = backup_dir();
    std::fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let name = format!(
        "etc-{}.tar.gz",
        chrono::Local::now().format("%Y-%m-%d_%H%M%S")
    );
    let out = dir.join(name);
    let st = std::process::Command::new("tar")
        .arg("-czf")
        .arg(&out)
        .args(["-C", "/"])
        .args(&rel)
        .status()
        .context("failed to run tar")?;
    if !st.success() {
        bail!("tar failed, no backup made");
    }
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(&out, std::fs::Permissions::from_mode(0o600));
    prune(&dir);
    Ok(out)
}

fn backups() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(backup_dir())
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .is_some_and(|n| n.to_string_lossy().starts_with("etc-"))
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

fn prune(dir: &Path) {
    let _ = dir;
    let all = backups();
    if all.len() > KEEP {
        for old in &all[..all.len() - KEEP] {
            let _ = std::fs::remove_file(old);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Changed {
    Yes,
    No,
    Unknown,
}

/// From `pacman -Qii <pkg>`: `MODIFIED\t/etc/x` / `UNMODIFIED\t/etc/x`.
pub fn parse_backup_status(qii: &str, file: &str) -> Changed {
    for line in qii.lines() {
        let mut f = line.split_whitespace();
        let (Some(a), Some(b)) = (f.next(), f.next()) else {
            continue;
        };
        // also accept "/etc/x [modified]"
        let (state, path) = if a.starts_with('/') { (b, a) } else { (a, b) };
        if path != file {
            continue;
        }
        return match state.trim_matches(['[', ']']).to_lowercase().as_str() {
            "modified" => Changed::Yes,
            "unmodified" => Changed::No,
            _ => Changed::Unknown,
        };
    }
    Changed::Unknown
}

/// Did anyone change this file since its package installed it?
pub fn changed(live: &Path) -> Changed {
    let path = live.to_string_lossy().to_string();
    let Ok(owner) = crate::pacman::command().args(["-Qoq", &path]).output() else {
        return Changed::Unknown;
    };
    let owner = String::from_utf8_lossy(&owner.stdout).trim().to_string();
    if owner.is_empty() {
        return Changed::Unknown;
    }
    match crate::pacman::command().args(["-Qii", &owner]).output() {
        Ok(o) => parse_backup_status(&String::from_utf8_lossy(&o.stdout), &path),
        Err(_) => Changed::Unknown,
    }
}

/// Files that decide whether the system boots or you can log in.
pub fn critical(live: &Path) -> bool {
    const FILES: &[&str] = &[
        "/etc/mkinitcpio.conf",
        "/etc/fstab",
        "/etc/crypttab",
        "/etc/pacman.conf",
        "/etc/sudoers",
        "/etc/default/grub",
        "/etc/passwd",
        "/etc/group",
        "/etc/shadow",
        "/etc/gshadow",
        "/etc/pam.d/system-auth",
        "/etc/pam.d/system-login",
        "/etc/locale.gen",
        "/etc/resolv.conf",
    ];
    let p = live.to_string_lossy();
    FILES.contains(&p.as_ref()) || p.starts_with("/etc/mkinitcpio.d/")
}

/// The key to press in pacdiff, and why.
pub fn advice(file: &Path, changed: Changed) -> (char, &'static str) {
    if is_pacsave(file) {
        return ('R', "old config of a removed package");
    }
    match changed {
        Changed::No => ('O', "never changed: take the new one"),
        Changed::Yes => ('R', "has your edits: keep yours"),
        Changed::Unknown => ('V', "look first, then R to keep yours"),
    }
}

/// The red box shown before merging.
pub fn help_box(backup: Option<&Path>, files: &[PathBuf]) -> Vec<String> {
    let red = |s: &str| style(s).red().bold().to_string();
    let dim = |s: &str| style(s).dim().to_string();
    let mut lines: Vec<String> = Vec::new();
    lines.push(red("⚠  CAREFUL: these files configure your system"));
    lines.push(String::new());
    let example = files
        .first()
        .map(|f| {
            live_file(f)
                .to_string_lossy()
                .trim_start_matches('/')
                .to_string()
        })
        .unwrap_or_else(|| "etc/pacman.conf".into());
    match backup {
        Some(b) => {
            let b = b.display().to_string();
            lines.push(format!("Backup made:     {}", style(&b).green().bold()));
            lines.push(format!(
                "Restore a file:  {}",
                style(format!("sudo tar -xzf {b} -C / {example}")).bold()
            ));
            lines.push(format!(
                "Restore all:     {}",
                style(format!("sudo tar -xzf {b} -C /")).bold()
            ));
        }
        None => lines.push(red("No backup could be made: merge by hand, carefully.")),
    }
    lines.push(format!(
        "Full help:       {}   {}",
        style(HELP).bold(),
        dim("(all backups: pala backups)")
    ));
    lines.push(String::new());

    // the table
    let rows: Vec<[String; 4]> = files
        .iter()
        .map(|f| {
            let live = live_file(f);
            let ch = if is_pacsave(f) {
                Changed::Unknown
            } else {
                changed(&live)
            };
            let (key, why) = advice(f, ch);
            let edited = match (is_pacsave(f), ch) {
                (true, _) => "package gone".to_string(),
                (_, Changed::Yes) => "yes".to_string(),
                (_, Changed::No) => "no".to_string(),
                (_, Changed::Unknown) => "?".to_string(),
            };
            let mut name = f.display().to_string();
            if critical(&live) {
                name.push_str(" ⚠");
            }
            [name, edited, key.to_string(), why.to_string()]
        })
        .collect();
    let head = ["File", "Edited?", "Press", "Why"];
    let mut w = [0usize; 4];
    for r in rows
        .iter()
        .map(|r| r.each_ref().map(|s| s.as_str()))
        .chain([head])
    {
        for (i, c) in r.iter().enumerate() {
            w[i] = w[i].max(measure_text_width(c));
        }
    }
    let cell = |s: &str, i: usize| format!("{s}{}", " ".repeat(w[i] - measure_text_width(s)));
    lines.push(dim(&format!(
        "{}  {}  {}  {}",
        cell(head[0], 0),
        cell(head[1], 1),
        cell(head[2], 2),
        head[3]
    )));
    for r in &rows {
        let name = if r[0].ends_with('⚠') {
            style(cell(&r[0], 0)).red().bold().to_string()
        } else {
            cell(&r[0], 0)
        };
        lines.push(format!(
            "{name}  {}  {}  {}",
            cell(&r[1], 1),
            style(cell(&r[2], 2)).bold(),
            dim(&r[3])
        ));
    }
    lines.push(dim("⚠ = boot or login depends on it: when unsure, press R"));
    lines.push(String::new());
    lines.push(format!(
        "{} view: {} yours, {} new   {} keep yours, drop the new one (safe)",
        style("V").bold(),
        style("left").bold(),
        style("right").bold(),
        style("R").bold()
    ));
    lines.push(format!(
        "{} take the new one, {}   {} auto-merge (experts)   {} later   {} quit",
        style("O").bold(),
        style("your edits are lost").red(),
        style("M").bold(),
        style("S").bold(),
        style("Q").bold()
    ));
    lines.push(dim(
        "in nvim:  ]c next difference   do take the block from the new file   :wqa save   :qa leave unchanged",
    ));
    lines
}

/// Draw lines in a red frame.
pub fn print_box(lines: &[String]) {
    let width = lines
        .iter()
        .map(|l| measure_text_width(l))
        .max()
        .unwrap_or(0);
    let border = |s: String| style(s).red().bold().to_string();
    println!("\n{}", border(format!("╭{}╮", "─".repeat(width + 2))));
    for l in lines {
        let pad = " ".repeat(width - measure_text_width(l));
        println!("{} {l}{pad} {}", border("│".into()), border("│".into()));
    }
    println!("{}", border(format!("╰{}╯", "─".repeat(width + 2))));
}

/// `pala backups`: the config backups and how to restore them.
pub fn list() -> Result<()> {
    let all = backups();
    if all.is_empty() {
        println!("No config backups yet ({}).", backup_dir().display());
        return Ok(());
    }
    println!(
        "{} {} {}",
        style("::").blue().bold(),
        style("Config backups").bold(),
        style(format!("({})", backup_dir().display())).dim()
    );
    for b in all.iter().rev() {
        let size = std::fs::metadata(b).map(|m| m.len()).unwrap_or(0);
        println!(
            "   {}  {}",
            b.file_name().unwrap_or_default().to_string_lossy(),
            style(crate::ui::bytes(size)).dim()
        );
    }
    let newest = all.last().unwrap().display();
    println!("\n   see what is inside:  sudo tar -tzf {newest}");
    println!("   restore one file:    sudo tar -xzf {newest} -C / etc/<file>");
    println!("   restore all of it:   sudo tar -xzf {newest} -C /");
    println!("   help:                {HELP}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_box_lines_up() {
        let files = [
            PathBuf::from("/etc/mkinitcpio.conf.pacnew"),
            PathBuf::from("/etc/pacman.d/mirrorlist.pacnew"),
            PathBuf::from("/etc/qtscrcpy/config.ini.pacsave"),
        ];
        let lines = help_box(
            Some(Path::new(
                "/var/lib/pala/backups/etc-2026-12-05_160102.tar.gz",
            )),
            &files,
        );
        if std::env::var_os("PALA_SHOW_BOX").is_some() {
            print_box(&lines);
        }
        assert!(lines.iter().any(|l| l.contains("Restore all")));
        assert!(lines.iter().any(|l| l.contains("mkinitcpio.conf.pacnew ⚠")));
    }

    #[test]
    fn reads_modified_status() {
        let qii = "Name            : mkinitcpio\nBackup Files    :\nMODIFIED\t/etc/mkinitcpio.conf\nUNMODIFIED\t/etc/mkinitcpio.d/default.preset\n";
        assert_eq!(
            parse_backup_status(qii, "/etc/mkinitcpio.conf"),
            Changed::Yes
        );
        assert_eq!(
            parse_backup_status(qii, "/etc/mkinitcpio.d/default.preset"),
            Changed::No
        );
        assert_eq!(parse_backup_status(qii, "/etc/other"), Changed::Unknown);
        assert_eq!(
            parse_backup_status("/etc/x [modified]\n", "/etc/x"),
            Changed::Yes
        );
    }

    #[test]
    fn advises_keys() {
        let pacnew = Path::new("/etc/mkinitcpio.conf.pacnew");
        assert_eq!(advice(pacnew, Changed::Yes).0, 'R');
        assert_eq!(advice(pacnew, Changed::No).0, 'O');
        assert_eq!(advice(pacnew, Changed::Unknown).0, 'V');
        assert_eq!(advice(Path::new("/etc/x.conf.pacsave"), Changed::No).0, 'R');
        assert!(critical(Path::new("/etc/mkinitcpio.conf")));
        assert!(!critical(Path::new("/etc/qtscrcpy/config.ini")));
        assert_eq!(live_file(pacnew), Path::new("/etc/mkinitcpio.conf"));
    }

    #[test]
    fn backs_up_and_restores_paths() {
        // tar paths are relative to /, so `tar -xzf b -C /` puts files back.
        let root = std::env::temp_dir().join(format!("pala-bk-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let live = root.join("a.conf");
        std::fs::write(&live, "mine\n").unwrap();
        std::fs::write(root.join("a.conf.pacnew"), "new\n").unwrap();
        // SAFETY: tests in this module do not read PALA_HISTORY concurrently.
        unsafe { std::env::set_var("PALA_HISTORY", root.join("h/history.json")) };
        let b = backup(&[root.join("a.conf.pacnew")]).unwrap();
        let out = std::process::Command::new("tar")
            .arg("-tzf")
            .arg(&b)
            .output()
            .unwrap();
        let listing = String::from_utf8_lossy(&out.stdout).to_string();
        let _ = std::fs::remove_dir_all(&root);
        let rel = live.to_string_lossy().trim_start_matches('/').to_string();
        assert!(listing.contains(&rel), "{listing}");
        assert!(listing.contains(&(rel + ".pacnew")), "{listing}");
    }
}
