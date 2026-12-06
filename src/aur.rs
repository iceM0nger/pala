//! AUR updates through the user's AUR helper (paru or yay).
//!
//! AUR helpers refuse to build as root, so when pala runs through sudo
//! they are started as the user who ran pala (SUDO_USER).
use crate::exec::which;
use crate::plan::{Action, Change, Step};
use crate::settings::settings;
use crate::vercmp::vercmp;
use anyhow::{Context, Result, bail};
use console::style;
use std::cmp::Ordering;
use std::process::{Command, Stdio};

/// Marks the AUR step in a transaction (it is not a pacman operation).
pub const AUR_OP: &str = "--aur";

pub fn is_aur(step: &Step) -> bool {
    step.op.first().is_some_and(|o| o == AUR_OP)
}

/// The helper to use, if any is configured and installed.
pub fn helper() -> Option<String> {
    let wanted = settings().aur_helper.as_deref()?;
    let candidates: &[&str] = match wanted {
        "auto" => &["paru", "yay"],
        "paru" => &["paru"],
        "yay" => &["yay"],
        _ => &[],
    };
    candidates.iter().find(|h| which(h)).map(|h| h.to_string())
}

fn is_root() -> bool {
    // SAFETY: geteuid has no preconditions.
    unsafe { libc::geteuid() == 0 }
}

/// The helper as a command run by the right user, or None when pala runs
/// as plain root (no user to build as).
fn command(helper: &str) -> Option<Command> {
    if !is_root() {
        return Some(Command::new(helper));
    }
    let user = std::env::var("SUDO_USER").ok().filter(|u| u != "root")?;
    let mut c = Command::new("sudo");
    c.args(["-H", "-u", &user, "--", helper]);
    Some(c)
}

/// `name old -> new` lines, as printed by `paru -Qua`, `yay -Qua` and
/// `checkupdates`. Ignored packages are skipped.
pub fn parse_updates(text: &str) -> Vec<(String, String, String)> {
    text.lines()
        .filter(|l| !l.contains("[ignored]"))
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            match f.as_slice() {
                [name, old, "->", new, ..] => {
                    Some((name.to_string(), old.to_string(), new.to_string()))
                }
                _ => None,
            }
        })
        .collect()
}

/// A real version ("1.2-1", "1:2.0-3"), not a word like "latest-commit".
fn is_version(v: &str) -> bool {
    let v = v.split_once(':').map_or(v, |(_, rest)| rest);
    v.starts_with(|c: char| c.is_ascii_digit())
}

pub fn to_changes(updates: Vec<(String, String, String)>) -> Vec<Change> {
    updates
        .into_iter()
        .map(|(name, old, new)| {
            // Devel packages: paru/yay report "latest-commit" instead of a
            // version when the upstream repo has new commits.
            let action = if !is_version(&new) {
                Action::Upgrade
            } else {
                match vercmp(&new, &old) {
                    Ordering::Less => Action::Downgrade,
                    _ => Action::Upgrade,
                }
            };
            Change {
                name,
                action,
                old_version: Some(old),
                new_version: Some(new),
                repo: "aur".into(),
                dl_size: 0,
                url: None,
                cached: false,
                isize_old: 0,
                isize_new: 0,
            }
        })
        .collect()
}

/// Raw `name old -> new` AUR updates (no root needed).
pub fn update_lines(helper: &str) -> Result<Vec<(String, String, String)>> {
    let mut cmd = command(helper).context("no user to run the AUR helper as")?;
    let out = cmd
        .arg("-Qua")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .with_context(|| format!("failed to run {helper}"))?;
    // Exit status 1 with no output just means "nothing to update".
    let text = String::from_utf8_lossy(&out.stdout);
    if !out.status.success() && !text.trim().is_empty() {
        bail!("{helper} -Qua failed");
    }
    Ok(parse_updates(&text))
}

/// The AUR step for a system upgrade, if there is anything to do.
pub fn plan() -> Option<Step> {
    let helper = helper()?;
    if is_root() && std::env::var("SUDO_USER").map_or(true, |u| u == "root") {
        crate::ui::warn("AUR updates skipped: run pala as your user (through sudo), not as root");
        return None;
    }
    match update_lines(&helper) {
        Ok(lines) if !lines.is_empty() => Some(Step {
            op: vec![AUR_OP.into(), helper],
            targets: vec![],
            changes: to_changes(lines),
            notices: vec![],
        }),
        Ok(_) => None,
        Err(e) => {
            crate::ui::warn(format!("AUR check failed: {e:#}"));
            None
        }
    }
}

/// A repo upgrade that was blocked by an AUR package which has an update
/// itself: `audit` 4.2.2 breaks `lib32-audit` 4.2.1, and the AUR has
/// `lib32-audit` 4.2.2. Neither can be upgraded alone (the helper installs
/// repo dependencies before it builds), so they are done as a pair.
#[derive(Debug, Clone, PartialEq)]
pub struct Pair {
    /// The held-back repo package (`audit`).
    pub repo: String,
    /// The AUR package that pinned it (`lib32-audit`).
    pub aur: String,
}

/// Blocked repo upgrades whose blocker has an AUR update in `step`.
pub fn pairs(blocked: &[crate::pacman::Notice], step: &Step) -> Vec<Pair> {
    blocked
        .iter()
        .filter_map(|n| match n {
            crate::pacman::Notice::Blocked {
                name, required_by, ..
            } if step.changes.iter().any(|c| &c.name == required_by) => Some(Pair {
                repo: name.clone(),
                aur: required_by.clone(),
            }),
            _ => None,
        })
        .collect()
}

/// `--ignore a,b` for the helper, so it does not upgrade repo packages the
/// repo step held back (a blocked upgrade, or `--ignore` on the command line)
/// while installing the dependencies of its builds.
fn ignore_args(held: &[String]) -> Vec<String> {
    if held.is_empty() {
        return vec![];
    }
    vec!["--ignore".into(), held.join(",")]
}

/// Build and install the AUR updates with the helper, in the terminal
/// (it may ask to review PKGBUILDs). pacman's hooks record what it installs.
pub fn upgrade(step: &Step, assume_yes: bool, held: &[String], pairs: &[Pair]) -> Result<()> {
    let helper = step.op.get(1).cloned().unwrap_or_else(|| "paru".into());
    println!(
        "\n{} {} {}",
        style("::").blue().bold(),
        style("AUR").bold(),
        style(format!(
            "({helper}, {} package{})",
            step.changes.len(),
            if step.changes.len() == 1 { "" } else { "s" }
        ))
        .dim()
    );
    // The pairs' AUR packages are left out here and done after.
    let mut skip: Vec<String> = held.to_vec();
    skip.extend(pairs.iter().map(|p| p.aur.clone()));
    let rest = step
        .changes
        .iter()
        .filter(|c| !skip.contains(&c.name))
        .count();
    if rest > 0 {
        let mut cmd = command(&helper).context("no user to run the AUR helper as")?;
        cmd.args(["-Sua"]);
        cmd.args(ignore_args(&skip));
        if assume_yes {
            cmd.arg("--noconfirm");
        }
        let status = cmd
            .status()
            .with_context(|| format!("failed to run {helper}"))?;
        if !status.success() {
            bail!("{helper} -Sua exited with {status}");
        }
    }
    for pair in pairs {
        upgrade_pair(&helper, pair, assume_yes)?;
    }
    Ok(())
}

/// Build and install the AUR package without the version check that ties
/// it to the old repo package, then upgrade the repo package. If the build
/// fails, nothing is installed and the repo package stays as it was.
fn upgrade_pair(helper: &str, pair: &Pair, assume_yes: bool) -> Result<()> {
    let Pair { repo, aur } = pair;
    println!(
        "\n{} {} {}",
        style("::").blue().bold(),
        style(format!("{aur} (AUR) and {repo} together")).bold(),
        style(format!(
            "(each needs the other's new version: {aur} first, then {repo})"
        ))
        .dim()
    );
    let mut cmd = command(helper).context("no user to run the AUR helper as")?;
    // -dd: skip the dependency check that would pull the new repo package
    // in before the build (and fail on the installed old AUR package).
    cmd.args(["-S", "-dd", aur]);
    if assume_yes {
        cmd.arg("--noconfirm");
    }
    let status = cmd
        .status()
        .with_context(|| format!("failed to run {helper}"))?;
    if !status.success() {
        bail!("{helper} -S {aur} exited with {status}; {repo} was not upgraded");
    }
    let mut pacman = Command::new("pacman");
    pacman.args(["-S", "--needed", repo]);
    if assume_yes {
        pacman.arg("--noconfirm");
    }
    let status = pacman.status().context("failed to run pacman")?;
    if !status.success() {
        bail!(
            "pacman -S {repo} exited with {status}: {aur} is new but {repo} is still old, \
             run `sudo pacman -S {repo}`"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairs_blocked_repo_package_with_aur_update() {
        let step = Step {
            op: vec![AUR_OP.into(), "paru".into()],
            targets: vec![],
            changes: to_changes(parse_updates(
                "lib32-audit 4.2.1-1 -> 4.2.2-1\nunisic-bin 0.8.9-1 -> 0.8.10-1\n",
            )),
            notices: vec![],
        };
        let blocked = |by: &str| crate::pacman::Notice::Blocked {
            name: "audit".into(),
            new: "4.2.2-1.1".into(),
            dependency: "audit=4.2.1".into(),
            required_by: by.into(),
        };
        assert_eq!(
            pairs(&[blocked("lib32-audit")], &step),
            vec![Pair {
                repo: "audit".into(),
                aur: "lib32-audit".into()
            }]
        );
        assert!(pairs(&[blocked("lib32-pam")], &step).is_empty());
    }

    #[test]
    fn passes_held_packages() {
        assert!(ignore_args(&[]).is_empty());
        assert_eq!(
            ignore_args(&["audit".into(), "linux".into()]),
            vec!["--ignore".to_string(), "audit,linux".to_string()]
        );
    }

    #[test]
    fn parses_update_lists() {
        let text = "freerdp-git 3.34.1.r135-1 -> 3.34.1.r261-1\n\
                    spotify 1:1.2-1 -> 1:1.2-1 [ignored]\n\
                    garbage line\n\
                    zen-browser-bin 1.18b-1 -> 1.17b-1\n\
                    psmoveapi-git 4.0.12.206.g256b629-1 -> latest-commit\n";
        let c = to_changes(parse_updates(text));
        assert_eq!(c.len(), 3);
        assert_eq!(c[2].action, Action::Upgrade, "latest-commit is an upgrade");
        assert_eq!(c[0].name, "freerdp-git");
        assert_eq!(c[0].action, Action::Upgrade);
        assert_eq!(c[0].repo, "aur");
        assert_eq!(c[1].action, Action::Downgrade);
    }
}
