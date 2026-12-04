//! Running the real pacman transaction under a pala progress bar.
use crate::pacman;
use crate::plan::Step;
use anyhow::{Context, Result, bail};
use console::style;
use indicatif::{ProgressBar, ProgressStyle};
use std::io::{BufRead, BufReader, Read};
use std::process::{Command, Stdio};
use std::sync::mpsc;

#[derive(Debug, PartialEq)]
pub enum Event<'a> {
    /// `installing foo...`, `upgrading foo...` (pacman --noprogressbar)
    Package {
        verb: &'a str,
        name: &'a str,
    },
    /// `(3/12) Arming ConditionNeedsUpdate...`
    Hook(&'a str),
    /// `checking keyring...`, `:: Running post-transaction hooks...`
    Status(&'a str),
    Warning(&'a str),
    Error(&'a str),
    Other(&'a str),
}

const VERBS: [&str; 5] = [
    "installing",
    "upgrading",
    "reinstalling",
    "downgrading",
    "removing",
];

fn strip_counter(line: &str) -> Option<&str> {
    let rest = line.strip_prefix('(')?;
    let (count, rest) = rest.split_once(") ")?;
    let (a, b) = count.split_once('/')?;
    (a.chars().all(|c| c.is_ascii_digit()) && b.chars().all(|c| c.is_ascii_digit())).then_some(rest)
}

pub fn classify(line: &str) -> Event<'_> {
    let trimmed = line.trim_end();
    let (counted, body) = match strip_counter(trimmed) {
        Some(rest) => (true, rest),
        None => (false, trimmed),
    };
    if let Some(stem) = body.strip_suffix("...") {
        for verb in VERBS {
            if let Some(name) = stem.strip_prefix(verb).and_then(|r| r.strip_prefix(' '))
                && !name.is_empty()
                && !name.contains(' ')
            {
                return Event::Package { verb, name };
            }
        }
    }
    if counted {
        return Event::Hook(body);
    }
    if let Some(w) = body.strip_prefix("warning: ") {
        return Event::Warning(w);
    }
    if let Some(e) = body.strip_prefix("error: ") {
        return Event::Error(e);
    }
    if body.ends_with("...")
        && (body.starts_with(":: ")
            || body.starts_with("checking ")
            || body.starts_with("loading "))
    {
        return Event::Status(body);
    }
    Event::Other(body)
}

fn pump(r: impl Read + Send + 'static, tx: mpsc::Sender<String>) {
    std::thread::spawn(move || {
        for line in BufReader::new(r).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
}

pub fn run_step(step: &Step) -> Result<()> {
    // stdbuf makes pacman line-buffered on a pipe, so the bar moves live.
    let mut cmd = if which("stdbuf") {
        let mut c = Command::new("stdbuf");
        c.args(["-oL", "-eL"]).arg(pacman::bin());
        c
    } else {
        Command::new(pacman::bin())
    };
    cmd.env("LC_ALL", "C")
        .env(crate::hook::OWN_TX, "1") // pala records this one itself
        .args(&step.op)
        .args(["--noconfirm", "--noprogressbar", "--"])
        .args(&step.targets)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .with_context(|| format!("failed to start {}", pacman::bin()))?;
    let (tx, rx) = mpsc::channel();
    pump(child.stdout.take().unwrap(), tx.clone());
    pump(child.stderr.take().unwrap(), tx);

    let total = step.changes.len() as u64;
    let pb = crate::ui::framed_bar(total, crate::ui::Frame::Count);
    pb.set_prefix(if step.is_remove() {
        "Removing"
    } else {
        "Installing"
    });
    pb.enable_steady_tick(std::time::Duration::from_millis(120));

    let mut errors = Vec::new();
    for line in rx {
        match classify(&line) {
            Event::Package { verb, name } => {
                pb.inc(1);
                pb.set_message(name.to_string());
                let v = match verb {
                    "removing" => style(verb).red(),
                    "upgrading" => style(verb).cyan(),
                    "downgrading" => style(verb).magenta(),
                    "reinstalling" => style(verb).blue(),
                    _ => style(verb).green(),
                };
                crate::ui::line(&pb, format!("{:>12} {}", v.bold(), name));
            }
            Event::Hook(h) => {
                pb.set_message(h.trim_end_matches("...").to_string());
                crate::ui::line(
                    &pb,
                    format!("{:>12} {}", style("hook").dim(), style(h).dim()),
                );
            }
            Event::Status(s) => pb.set_message(
                s.trim_start_matches(":: ")
                    .trim_end_matches("...")
                    .to_string(),
            ),
            // Already shown in the plan (Warning / Held back / Reinstalling / Skipped).
            Event::Warning(w) if shown_in_plan(w) => {}
            Event::Warning(w) => {
                crate::ui::line(&pb, format!("{} {w}", style("warning:").yellow().bold()))
            }
            Event::Error(e) => {
                crate::ui::line(&pb, format!("{} {e}", style("error:").red().bold()));
                errors.push(e.to_string());
            }
            Event::Other(o) if !o.trim().is_empty() => {
                crate::ui::line(&pb, format!("{:>12} {}", "", style(o).dim()))
            }
            Event::Other(_) => {}
        }
    }
    let status = child.wait()?;
    pb.set_message(format!("{total} packages"));
    pb.finish();
    if !status.success() {
        bail!(
            "pacman {} exited with {status}{}",
            step.op.join(" "),
            errors.first().map(|e| format!(": {e}")).unwrap_or_default()
        );
    }
    Ok(())
}

/// What one line of `pacman -Sy --noprogressbar` means.
#[derive(Debug, PartialEq)]
pub enum SyncLine<'a> {
    UpToDate(&'a str),
    Downloading(&'a str),
    Header,
    Warning(&'a str),
    Error(&'a str),
    Other(&'a str),
}

pub fn classify_sync(line: &str) -> SyncLine<'_> {
    let l = line.trim();
    if let Some(repo) = l.strip_suffix(" is up to date") {
        return SyncLine::UpToDate(repo);
    }
    if let Some(repo) = l.strip_suffix(" downloading...") {
        return SyncLine::Downloading(repo.trim_end_matches(".db").trim_end_matches(".files"));
    }
    if l.starts_with(":: Synchronizing") {
        return SyncLine::Header;
    }
    if let Some(w) = l.strip_prefix("warning: ") {
        return SyncLine::Warning(w);
    }
    if let Some(e) = l.strip_prefix("error: ") {
        return SyncLine::Error(e);
    }
    SyncLine::Other(l)
}

/// `pacman -Sy` / `-Syy`, one line per repo as each one finishes.
pub fn sync_dbs(level: usize, extra: &[String]) -> Result<()> {
    let th = crate::theme::theme();
    let repos = crate::conf::PacConf::repos();
    let width = repos.iter().map(|r| r.len()).max().unwrap_or(12);
    let force = level > 1;
    let sync_dir = crate::conf::PacConf::load()
        .map(|c| c.db_path.join("sync"))
        .unwrap_or_else(|_| "/var/lib/pacman/sync".into());
    let before: std::collections::HashMap<String, Option<(std::time::SystemTime, u64)>> = repos
        .iter()
        .map(|r| (r.clone(), db_stamp(&sync_dir, r)))
        .collect();
    println!(
        "{} {}",
        style("::").blue().bold(),
        style(if force {
            "Synchronizing package databases (forced)"
        } else {
            "Synchronizing package databases"
        })
        .bold()
    );

    let mut cmd = if which("stdbuf") {
        let mut c = Command::new("stdbuf");
        c.args(["-oL", "-eL"]).arg(pacman::bin());
        c
    } else {
        Command::new(pacman::bin())
    };
    cmd.env("LC_ALL", "C")
        .arg(format!("-S{}", "y".repeat(level.clamp(1, 2))))
        .arg("--noprogressbar")
        .args(extra)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .with_context(|| format!("failed to start {}", pacman::bin()))?;
    let (tx, rx) = mpsc::channel();
    pump(child.stdout.take().unwrap(), tx.clone());
    pump(child.stderr.take().unwrap(), tx);

    let sp = ProgressBar::new_spinner();
    sp.set_style(ProgressStyle::with_template(" {spinner:.cyan} {msg:.dim}").unwrap());
    sp.enable_steady_tick(std::time::Duration::from_millis(80));
    let total = repos.len();
    let mut started: Vec<String> = Vec::new();
    let mut errors = Vec::new();
    sp.set_message(format!("checking {total} repos"));
    for line in rx {
        match classify_sync(&line) {
            // Without a terminal pacman says "downloading..." for every repo,
            // even unchanged ones, so these only show progress. The real
            // status comes from the database files below.
            SyncLine::UpToDate(repo) | SyncLine::Downloading(repo) => {
                if !started.iter().any(|r| r == repo) {
                    started.push(repo.to_string());
                }
                sp.set_message(format!("{}/{total} repos · {repo}", started.len()));
            }
            SyncLine::Header => {}
            SyncLine::Warning(w) => {
                crate::ui::line(&sp, format!("{} {w}", style("warning:").yellow().bold()))
            }
            SyncLine::Error(e) => {
                crate::ui::line(&sp, format!("{} {e}", style("error:").red().bold()));
                errors.push(e.to_string());
            }
            SyncLine::Other(o) if !o.is_empty() => {
                crate::ui::line(&sp, format!("   {}", style(o).dim()))
            }
            SyncLine::Other(_) => {}
        }
    }
    let status = child.wait()?;
    sp.finish_and_clear();

    let mut fetched = 0usize;
    let list: Vec<String> = if repos.is_empty() { started } else { repos };
    for repo in &list {
        let changed = db_stamp(&sync_dir, repo) != before.get(repo).cloned().flatten();
        let (mark, state) = if changed {
            fetched += 1;
            (style("↓").cyan().bold(), style("updated").green())
        } else {
            (style("✓").green(), style("up to date").dim())
        };
        println!(
            " {mark} {}  {state}",
            th.repo.paint(&format!("{repo:<width$}"), false)
        );
    }
    if !status.success() {
        bail!(
            "database sync failed ({status}){}",
            errors.first().map(|e| format!(": {e}")).unwrap_or_default()
        );
    }
    let summary = if fetched == 0 {
        "all databases up to date".to_string()
    } else {
        format!("{fetched} updated, {} up to date", list.len() - fetched)
    };
    println!("   {}", style(summary).dim());
    Ok(())
}

/// Modification time and size of a repo's sync database, if it exists.
fn db_stamp(dir: &std::path::Path, repo: &str) -> Option<(std::time::SystemTime, u64)> {
    let m = std::fs::metadata(dir.join(format!("{repo}.db"))).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// pacman repeats its planning warnings while it runs; pala already showed
/// those as rows, so only unknown warnings get printed again.
pub fn shown_in_plan(warning: &str) -> bool {
    !matches!(pacman::parse_warning(warning), pacman::Notice::Other(_))
}

fn which(bin: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(bin).is_file()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_warnings_not_repeated() {
        assert!(shown_in_plan(
            "spice: local (0.16.0-5.1) is newer than extra (0.16.0-5)"
        ));
        assert!(shown_in_plan(
            "mesa: ignoring package upgrade (1:25.2.1-1 => 1:25.2.3-1)"
        ));
        assert!(shown_in_plan(
            "libplist-2.7.0-3.1 is up to date -- reinstalling"
        ));
        assert!(!shown_in_plan(
            "/etc/pacman.d/mirrorlist installed as /etc/pacman.d/mirrorlist.pacnew"
        ));
    }

    #[test]
    fn classifies_sync_output() {
        assert_eq!(
            classify_sync(" core is up to date"),
            SyncLine::UpToDate("core")
        );
        assert_eq!(
            classify_sync(" cachyos-extra-znver4 is up to date"),
            SyncLine::UpToDate("cachyos-extra-znver4")
        );
        assert_eq!(
            classify_sync(" extra downloading..."),
            SyncLine::Downloading("extra")
        );
        assert_eq!(
            classify_sync(":: Synchronizing package databases..."),
            SyncLine::Header
        );
        assert_eq!(
            classify_sync("error: failed retrieving file 'x.db'"),
            SyncLine::Error("failed retrieving file 'x.db'")
        );
    }

    #[test]
    fn classifies_pacman_output() {
        assert_eq!(
            classify("installing nano..."),
            Event::Package {
                verb: "installing",
                name: "nano"
            }
        );
        assert_eq!(
            classify("(2/5) upgrading linux..."),
            Event::Package {
                verb: "upgrading",
                name: "linux"
            }
        );
        assert_eq!(
            classify("(1/12) Arming ConditionNeedsUpdate..."),
            Event::Hook("Arming ConditionNeedsUpdate...")
        );
        assert_eq!(
            classify(":: Running post-transaction hooks..."),
            Event::Status(":: Running post-transaction hooks...")
        );
        assert_eq!(
            classify("checking keyring..."),
            Event::Status("checking keyring...")
        );
        assert_eq!(
            classify("warning: foo is up to date -- reinstalling"),
            Event::Warning("foo is up to date -- reinstalling")
        );
        assert_eq!(
            classify("==> Building image"),
            Event::Other("==> Building image")
        );
    }
}
