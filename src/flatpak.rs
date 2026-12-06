//! Flatpak updates, for the system installation and the user's own.
//!
//! The system installation is updated as root; the user installation
//! (~/.local/share/flatpak) as the user who ran pala (SUDO_USER).
use crate::exec::which;
use crate::plan::{Action, Change, Step};
use crate::settings::settings;
use anyhow::{Context, Result, bail};
use console::style;
use std::collections::HashMap;
use std::process::{Command, Stdio};

/// Marks the Flatpak step in a transaction (it is not a pacman operation).
pub const FLATPAK_OP: &str = "--flatpak";

pub fn is_flatpak(step: &Step) -> bool {
    step.op.first().is_some_and(|o| o == FLATPAK_OP)
}

pub fn enabled() -> bool {
    settings().flatpak && which("flatpak")
}

fn is_root() -> bool {
    // SAFETY: geteuid has no preconditions.
    unsafe { libc::geteuid() == 0 }
}

/// Which installation a command works on.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Install {
    System,
    User,
}

impl Install {
    fn flag(self) -> &'static str {
        match self {
            Install::System => "--system",
            Install::User => "--user",
        }
    }
}

/// `flatpak <flag>` run by the right account, or None when there is no
/// user to run a user-installation command as.
fn command(install: Install) -> Option<Command> {
    let mut c = if install == Install::User && is_root() {
        let user = std::env::var("SUDO_USER").ok().filter(|u| u != "root")?;
        let mut c = Command::new("sudo");
        c.args(["-H", "-u", &user, "--", "flatpak"]);
        c
    } else {
        Command::new("flatpak")
    };
    c.arg(install.flag());
    Some(c)
}

fn output(install: Install, args: &[&str]) -> Result<String> {
    let mut cmd = command(install).context("no user to run flatpak as")?;
    let out = cmd
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .context("failed to run flatpak")?;
    if !out.status.success() {
        bail!(
            "flatpak {} {} failed: {}",
            install.flag(),
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Rows of `--columns=application,version,branch` output, tab separated.
/// Header lines (only printed to a terminal) are skipped.
fn parse_rows(text: &str) -> Vec<(String, String, String)> {
    let mut seen = std::collections::HashSet::new();
    text.lines()
        .filter_map(|l| {
            let mut f = l.split('\t').map(str::trim);
            let app = f.next()?.to_string();
            if !app.contains('.') || app.contains(' ') {
                return None;
            }
            let version = f.next().unwrap_or("").to_string();
            let branch = f.next().unwrap_or("").to_string();
            Some((app, version, branch))
        })
        .filter(|(a, _, b)| seen.insert(format!("{a}/{b}")))
        .collect()
}

/// A short name for an application ID: `org.mozilla.firefox` stays as it
/// is, but `org.freedesktop.Platform.GL.nvidia-620-85-02` is easier to read
/// with its branch when the version is unknown.
fn label(app: &str, branch: &str, version: &str) -> String {
    if version.is_empty() && !branch.is_empty() {
        format!("{app}//{branch}")
    } else {
        app.to_string()
    }
}

fn to_changes(
    updates: Vec<(String, String, String)>,
    installed: &HashMap<String, String>,
    repo: &str,
) -> Vec<Change> {
    updates
        .into_iter()
        .map(|(app, new, branch)| {
            let old = installed
                .get(&format!("{app}/{branch}"))
                .cloned()
                .unwrap_or_default();
            Change {
                name: label(&app, &branch, &new),
                action: Action::Upgrade,
                old_version: Some(old),
                new_version: Some(if new.is_empty() { "new".into() } else { new }),
                repo: repo.into(),
                dl_size: 0,
                url: None,
                cached: false,
                isize_old: 0,
                isize_new: 0,
            }
        })
        .collect()
}

fn updates_in(install: Install) -> Result<Vec<Change>> {
    let cols = "--columns=application,version,branch";
    let updates = parse_rows(&output(install, &["remote-ls", "--updates", cols])?);
    if updates.is_empty() {
        return Ok(vec![]);
    }
    let installed: HashMap<String, String> = parse_rows(&output(install, &["list", cols])?)
        .into_iter()
        .map(|(a, v, b)| (format!("{a}/{b}"), v))
        .collect();
    let repo = match install {
        Install::System => "flatpak",
        Install::User => "flatpak-user",
    };
    Ok(to_changes(updates, &installed, repo))
}

/// Pending updates in both installations. A user installation that does
/// not exist or has no remotes simply has none.
pub fn updates() -> Result<Vec<Change>> {
    let mut all = updates_in(Install::System)?;
    if let Ok(user) = updates_in(Install::User) {
        all.extend(user);
    }
    Ok(all)
}

/// The Flatpak step for a system upgrade, if there is anything to do.
pub fn plan() -> Option<Step> {
    if !enabled() {
        return None;
    }
    match updates() {
        Ok(changes) if !changes.is_empty() => Some(Step {
            op: vec![FLATPAK_OP.into()],
            targets: vec![],
            changes,
            notices: vec![],
        }),
        Ok(_) => None,
        Err(e) => {
            crate::ui::warn(format!("Flatpak check failed: {e:#}"));
            None
        }
    }
}

/// Lines of a stream, split at `\n` and at the `\r` flatpak redraws with.
fn pump(pipe: impl std::io::Read + Send + 'static, tx: std::sync::mpsc::Sender<String>) {
    std::thread::spawn(move || {
        let mut pipe = pipe;
        let mut buf = [0u8; 4096];
        let mut line = Vec::new();
        while let Ok(n) = pipe.read(&mut buf) {
            if n == 0 {
                break;
            }
            for &b in &buf[..n] {
                if b == b'\n' || b == b'\r' {
                    if !line.is_empty() {
                        let _ = tx.send(String::from_utf8_lossy(&line).into_owned());
                        line.clear();
                    }
                } else {
                    line.push(b);
                }
            }
        }
        if !line.is_empty() {
            let _ = tx.send(String::from_utf8_lossy(&line).into_owned());
        }
    });
}

/// The application ID in a change name (`id//branch` when shown with it).
fn app_id(name: &str) -> &str {
    name.split("//").next().unwrap_or(name)
}

/// Run `flatpak update` for each installation that has updates, behind
/// pala's progress bar and install lines.
pub fn upgrade(step: &Step) -> Result<()> {
    let total = step.changes.len() as u64;
    let pb = crate::ui::framed_bar(total, crate::ui::Frame::Count);
    pb.set_prefix("Flatpak");
    pb.enable_steady_tick(std::time::Duration::from_millis(120));
    let mut shown: std::collections::HashSet<String> = std::collections::HashSet::new();
    let show = |c: &crate::plan::Change, pb: &indicatif::ProgressBar| {
        let old = c.old_version.as_deref().filter(|v| !v.is_empty());
        let line = match old {
            Some(o) => {
                crate::ui::install_line("upgrading", &c.name, Some(o), c.new_version.as_deref())
            }
            None => crate::ui::install_line("upgrading", &c.name, None, None),
        };
        crate::ui::line(pb, line);
        pb.inc(1);
    };
    for (install, repo) in [
        (Install::System, "flatpak"),
        (Install::User, "flatpak-user"),
    ] {
        let changes: Vec<&crate::plan::Change> =
            step.changes.iter().filter(|c| c.repo == repo).collect();
        if changes.is_empty() {
            continue;
        }
        let mut cmd = command(install).context("no user to run flatpak as")?;
        // The plan was already confirmed: nothing more to ask.
        let mut child = cmd
            .args(["update", "--noninteractive", "-y"])
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("failed to run flatpak")?;
        let (tx, rx) = std::sync::mpsc::channel();
        pump(
            child.stdout.take().context("no flatpak output")?,
            tx.clone(),
        );
        pump(child.stderr.take().context("no flatpak output")?, tx);
        let mut tail: std::collections::VecDeque<String> = Default::default();
        for line in rx {
            // Updating 1/2… org.mozilla.firefox stable … : mark it done
            // when flatpak moves on to it (or finishes).
            for c in &changes {
                if !shown.contains(&c.name) && line.contains(app_id(&c.name)) {
                    shown.insert(c.name.clone());
                    show(c, &pb);
                }
            }
            pb.set_message(line.trim().chars().take(60).collect::<String>());
            tail.push_back(line);
            if tail.len() > 20 {
                tail.pop_front();
            }
        }
        let status = child.wait()?;
        if !status.success() {
            pb.finish_and_clear();
            for l in &tail {
                println!("   {}", style(l).dim());
            }
            bail!("flatpak {} update exited with {status}", install.flag());
        }
        for c in &changes {
            if shown.insert(c.name.clone()) {
                show(c, &pb);
            }
        }
    }
    pb.finish_and_clear();
    Ok(())
}

/// Runtimes no installed app uses, from the list `flatpak uninstall
/// --unused` prints before it asks (answered with no).
pub fn parse_unused(out: &str) -> Vec<String> {
    out.lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            let num = f.next()?;
            let id = f.next()?;
            let n = num.strip_suffix('.')?;
            (n.parse::<u32>().is_ok() && id.contains('.')).then(|| id.to_string())
        })
        .collect()
}

pub fn unused() -> Vec<String> {
    let mut out = Vec::new();
    for (install, label) in [(Install::System, ""), (Install::User, " (user)")] {
        let Some(mut cmd) = command(install) else {
            continue;
        };
        let Ok(mut child) = cmd
            .args(["uninstall", "--unused"])
            .env("LC_ALL", "C")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        else {
            continue;
        };
        if let Some(mut stdin) = child.stdin.take() {
            use std::io::Write;
            let _ = stdin.write_all(b"n\n");
        }
        if let Ok(o) = child.wait_with_output() {
            out.extend(
                parse_unused(&String::from_utf8_lossy(&o.stdout))
                    .into_iter()
                    .map(|id| format!("{id}{label}")),
            );
        }
    }
    out
}

pub fn remove_unused() -> Result<()> {
    for install in [Install::System, Install::User] {
        let Some(mut cmd) = command(install) else {
            continue;
        };
        let out = cmd
            .args(["uninstall", "--unused", "--noninteractive", "-y"])
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .output()
            .context("failed to run flatpak")?;
        if !out.status.success() {
            bail!(
                "flatpak {} uninstall --unused failed: {}",
                install.flag(),
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_unused_runtimes() {
        let out = "These runtimes in installation 'system' are not used:\n\n\
                   \x20       ID                                            Branch  Op\n\
                   \x201.     org.freedesktop.Platform.GL.nvidia-580-95-05  1.4     r\n\
                   \x202.     org.kde.Platform                              6.8     r\n";
        assert_eq!(
            parse_unused(out),
            vec![
                "org.freedesktop.Platform.GL.nvidia-580-95-05",
                "org.kde.Platform"
            ]
        );
    }

    #[test]
    fn parses_flatpak_rows() {
        let text = "Application ID\tVersion\tBranch\n\
                    org.mozilla.firefox\t133.0\tstable\n\
                    org.freedesktop.Platform.GL.nvidia-620-85-02\t\t1.4\n\
                    org.mozilla.firefox\t133.0\tstable\n";
        let rows = parse_rows(text);
        assert_eq!(rows.len(), 2, "header and duplicate skipped");
        let installed = HashMap::from([("org.mozilla.firefox/stable".into(), "132.0".into())]);
        let c = to_changes(rows, &installed, "flatpak");
        assert_eq!(c[0].name, "org.mozilla.firefox");
        assert_eq!(c[0].old_version.as_deref(), Some("132.0"));
        assert_eq!(c[0].new_version.as_deref(), Some("133.0"));
        assert_eq!(
            c[1].name,
            "org.freedesktop.Platform.GL.nvidia-620-85-02//1.4"
        );
        assert_eq!(c[1].new_version.as_deref(), Some("new"));
        assert_eq!(c[1].repo, "flatpak");
    }
}
