//! Transaction history in /var/lib/pala/history.json.
use crate::conf::PacConf;
use crate::plan::{Action, Change};
use crate::ui::{self, new_table};
use anyhow::{Context, Result, anyhow};
use comfy_table::{Cell, Color};
use console::style;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub id: u32,
    pub date: String,
    pub command: String,
    pub user: String,
    pub changes: Vec<Change>,
}

fn path() -> PathBuf {
    std::env::var_os("PALA_HISTORY")
        .map(PathBuf::from)
        .unwrap_or_else(|| "/var/lib/pala/history.json".into())
}

/// The folder holding the history (and the hook's snapshot).
pub fn dir() -> PathBuf {
    path()
        .parent()
        .map(PathBuf::from)
        .unwrap_or_else(|| "/var/lib/pala".into())
}

pub fn load() -> Result<Vec<Entry>> {
    let p = path();
    if !p.exists() {
        return Ok(Vec::new());
    }
    let data = fs::read_to_string(&p).with_context(|| format!("cannot read {}", p.display()))?;
    serde_json::from_str(&data).with_context(|| format!("{} is corrupt", p.display()))
}

pub fn record(command: &str, changes: Vec<Change>) -> Result<u32> {
    let mut all = load()?;
    let id = all.iter().map(|e| e.id).max().unwrap_or(0) + 1;
    let user = std::env::var("SUDO_USER")
        .or_else(|_| std::env::var("USER"))
        .unwrap_or_else(|_| "root".into());
    all.push(Entry {
        id,
        date: chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        command: command.to_string(),
        user,
        changes,
    });
    let p = path();
    if let Some(dir) = p.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = p.with_extension("json.tmp");
    fs::write(&tmp, serde_json::to_string_pretty(&all)?)?;
    fs::rename(&tmp, &p)?;
    Ok(id)
}

/// The command as shown in the list. Older entries were saved without the
/// "pala" in front, and hook entries with pacman's full command line.
pub fn display_command(cmd: &str) -> String {
    let (main, via) = match cmd.split_once(" · via ") {
        Some((m, v)) => (m, Some(v)),
        None => (cmd, None),
    };
    let first = main.split_whitespace().next().unwrap_or("");
    let main = if first == "pacman" {
        let words: Vec<String> = main
            .trim_end_matches('…')
            .split_whitespace()
            .map(str::to_string)
            .collect();
        crate::hook::shorten(&words)
    } else if first.starts_with('-')
        || matches!(
            first,
            "install"
                | "i"
                | "remove"
                | "rm"
                | "r"
                | "upgrade"
                | "up"
                | "u"
                | "update"
                | "history"
                | "h"
        )
    {
        format!("pala {main}")
    } else {
        main.to_string()
    };
    match via {
        Some(v) => format!("{main} · via {v}"),
        None => main,
    }
}

pub fn get(id: u32) -> Result<Entry> {
    load()?
        .into_iter()
        .find(|e| e.id == id)
        .ok_or_else(|| anyhow!("no history entry with id {id}"))
}

pub fn print_list() -> Result<()> {
    let all = load()?;
    if all.is_empty() {
        println!("No history yet.");
        return Ok(());
    }
    let mut t = new_table(&["ID", "Command", "Date and Time", "Altered", "User"]);
    for e in all.iter().rev() {
        t.add_row(vec![
            Cell::new(e.id).fg(Color::Cyan),
            Cell::new(display_command(&e.command)),
            Cell::new(&e.date),
            Cell::new(e.changes.len()),
            Cell::new(&e.user).fg(Color::DarkGrey),
        ]);
    }
    println!("{t}");
    Ok(())
}

pub fn print_info(id: u32) -> Result<()> {
    let e = get(id)?;
    println!(
        "{} {}  {}  {}",
        style(format!("#{}", e.id)).cyan().bold(),
        style(display_command(&e.command)).bold(),
        e.date,
        style(&e.user).dim()
    );
    let th = crate::theme::theme();
    let mut t = new_table(&[
        "Action",
        "Package",
        "Old Version",
        "New Version",
        "Repository",
    ]);
    for c in &e.changes {
        let (word, color) = match c.action {
            Action::Install => ("Installed", Color::Green),
            Action::Upgrade => ("Upgraded", Color::Cyan),
            Action::Downgrade => ("Downgraded", Color::Magenta),
            Action::Reinstall => ("Reinstalled", Color::Blue),
            Action::Remove => ("Removed", Color::Red),
        };
        t.add_row(vec![
            Cell::new(word).fg(color),
            th.name
                .cell(Cell::new(&c.name).add_attribute(comfy_table::Attribute::Bold)),
            th.old_version
                .cell(Cell::new(c.old_version.as_deref().unwrap_or(""))),
            th.new_version
                .cell(Cell::new(c.new_version.as_deref().unwrap_or(""))),
            th.repo.cell(Cell::new(&c.repo)),
        ]);
    }
    println!("{t}");
    Ok(())
}

/// The pacman operations that reverse an entry: removals first, then restores.
pub fn undo_specs(id: u32, conf: &PacConf) -> Result<Vec<(Vec<String>, Vec<String>)>> {
    let e = get(id)?;
    let mut remove = Vec::new();
    let mut files = Vec::new();
    let mut repo = Vec::new();
    for c in &e.changes {
        match c.action {
            Action::Install => remove.push(c.name.clone()),
            Action::Reinstall => {}
            Action::Remove => {
                let old = c.old_version.as_deref().unwrap_or_default();
                match conf.cached_version(&c.name, old) {
                    Some(p) => files.push(p.to_string_lossy().into_owned()),
                    None => repo.push(c.name.clone()),
                }
            }
            Action::Upgrade | Action::Downgrade => {
                let old = c.old_version.as_deref().unwrap_or_default();
                match conf.cached_version(&c.name, old) {
                    Some(p) => files.push(p.to_string_lossy().into_owned()),
                    None => ui::warn(format!(
                        "{} {old} is not in the package cache; leaving it at {}",
                        c.name,
                        c.new_version.as_deref().unwrap_or("?")
                    )),
                }
            }
        }
    }
    let mut specs = Vec::new();
    if !remove.is_empty() {
        specs.push((vec!["-R".to_string()], remove));
    }
    if !files.is_empty() {
        specs.push((vec!["-U".to_string()], files));
    }
    if !repo.is_empty() {
        specs.push((vec!["-S".to_string()], repo));
    }
    Ok(specs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn displays_commands() {
        assert_eq!(display_command("-Syu"), "pala -Syu");
        assert_eq!(display_command("pala -Syu"), "pala -Syu");
        assert_eq!(display_command("upgrade -y"), "pala upgrade -y");
        assert_eq!(
            display_command(
                "pacman --upgrade --color=always --noconfirm -- psmoveapi-git-4.0.12.206.g256b629-1-x86_64\u{2026} · via arch-update › paru"
            ),
            "pacman -U psmoveapi-git · via arch-update › paru"
        );
        assert_eq!(
            display_command(
                "pacman --upgrade --color=always --noconfirm -- freerdp-git-3.34.1.r261.gb761b3b-1-x86_64.\u{2026} · via arch-update › paru"
            ),
            "pacman -U freerdp-git · via arch-update › paru"
        );
    }
}
