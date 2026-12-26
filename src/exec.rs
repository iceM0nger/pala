//! Running the real pacman transaction under a pala progress bar.
use crate::pacman;
use crate::plan::{Action, Change, Step};
use anyhow::{Context, Result, bail};
use console::style;
use indicatif::{ProgressBar, ProgressStyle};
use std::io::{BufRead, BufReader, Read, Write};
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

/// Output of the transaction pacman: whole lines, and questions that wait
/// for an answer (printed without a newline).
enum Msg {
    Line(String),
    Prompt(String),
}

/// Like `pump`, but also passes on an unfinished line when it is a pacman
/// question ("... [Y/n] ", "... [y/N] ", "Enter a number (default=1): ").
fn pump_prompts(mut r: impl Read + Send + 'static, tx: mpsc::Sender<Msg>) {
    std::thread::spawn(move || {
        let mut pending: Vec<u8> = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let n = match r.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            pending.extend_from_slice(&buf[..n]);
            while let Some(i) = pending.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = pending.drain(..=i).collect();
                let text = String::from_utf8_lossy(&line[..i])
                    .trim_end_matches('\r')
                    .to_string();
                if tx.send(Msg::Line(text)).is_err() {
                    return;
                }
            }
            let text = String::from_utf8_lossy(&pending).to_string();
            if is_prompt(&text) {
                pending.clear();
                if tx.send(Msg::Prompt(text)).is_err() {
                    return;
                }
            }
        }
        if !pending.is_empty() {
            let _ = tx.send(Msg::Line(String::from_utf8_lossy(&pending).to_string()));
        }
    });
}

/// The line right after an answered question that only repeats the answer
/// (pacman echoes what it read from a pipe).
fn is_echo(answer: Option<&str>, line: &str) -> bool {
    answer.is_some_and(|a| line.trim() == a.trim())
}

fn is_prompt(text: &str) -> bool {
    text.ends_with("[Y/n] ") || text.ends_with("[y/N] ") || text.ends_with("): ")
}

/// pala already asked "Do you want to continue?", so pacman's own final
/// question is answered with yes. Anything else is a real question.
fn is_final_question(q: &str) -> bool {
    q.contains("Proceed with installation?")
        || q.contains("Proceed with download?")
        || q.contains("Do you want to remove these packages?")
}

/// Ask the user one of pacman's questions; empty answer = pacman's default.
fn ask_user(question: &str) -> String {
    let q = question.trim_end();
    let q = q.strip_prefix(":: ").unwrap_or(q);
    let (text, hint) = match q.rfind(" [") {
        Some(i) if q.ends_with(']') => (&q[..i], &q[i + 1..]),
        _ => (q, ""),
    };
    eprint!(
        "{} {} {} ",
        style("::").blue().bold(),
        style(text).bold(),
        style(hint).dim()
    );
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    let _ = std::io::stdin().lock().read_line(&mut line);
    if !std::io::IsTerminal::is_terminal(&std::io::stdin()) {
        eprintln!("{}", line.trim()); // no echo from a pipe: end the line
    }
    line.trim().to_string()
}

/// Run one pacman transaction. Returns the step with what really happened:
/// packages pacman removed on its own (an accepted conflict) are added.
pub fn run_step(step: &Step, assume_yes: bool) -> Result<Step> {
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
        .args(["--noprogressbar", "--"])
        .args(&step.targets)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .with_context(|| format!("failed to start {}", pacman::bin()))?;
    let mut answers = child.stdin.take();
    let (tx, rx) = mpsc::channel();
    pump_prompts(child.stdout.take().unwrap(), tx.clone());
    pump_prompts(child.stderr.take().unwrap(), tx);
    let before = pacman::installed_versions().unwrap_or_default();
    let mut done = step.clone();

    let total = step.changes.len() as u64;
    let pb = crate::ui::framed_bar(total, crate::ui::Frame::Count);
    pb.set_prefix(if step.is_remove() {
        "Removing"
    } else {
        "Installing"
    });
    pb.enable_steady_tick(std::time::Duration::from_millis(120));

    let mut errors = Vec::new();
    // pacman prints the answer it reads from a pipe on a line of its own
    // ("y"): its question is hidden or already shown, so drop the echo.
    let mut echo: Option<String> = None;
    for msg in rx {
        let line = match msg {
            Msg::Line(l) => {
                let was = echo.take();
                if is_echo(was.as_deref(), &l) {
                    continue;
                }
                l
            }
            Msg::Prompt(q) => {
                let answer = if is_final_question(&q) {
                    "y".to_string()
                } else if assume_yes {
                    String::new() // pacman's default, as with --noconfirm
                } else {
                    pb.suspend(|| ask_user(&q))
                };
                crate::txlog::line(format!("{} {answer}", q.trim_end()));
                if !is_final_question(&q) && assume_yes {
                    let shown = if answer.is_empty() {
                        "default"
                    } else {
                        &answer
                    };
                    crate::ui::line(
                        &pb,
                        format!(
                            "{:>12} {} {}",
                            "",
                            style(q.trim_end()).dim(),
                            style(shown).bold()
                        ),
                    );
                }
                if let Some(w) = answers.as_mut() {
                    let _ = writeln!(w, "{answer}");
                    let _ = w.flush();
                }
                echo = Some(answer);
                continue;
            }
        };
        match classify(&line) {
            Event::Package { verb, name } => {
                if pb.position() >= pb.length().unwrap_or(0) {
                    pb.inc_length(1);
                }
                if verb == "removing" && !done.changes.iter().any(|c| c.name == name) {
                    done.changes.push(Change {
                        name: name.to_string(),
                        action: Action::Remove,
                        old_version: before.get(name).cloned(),
                        new_version: None,
                        repo: "local".into(),
                        dl_size: 0,
                        url: None,
                        cached: false,
                        isize_old: 0,
                        isize_new: 0,
                    });
                }
                pb.inc(1);
                pb.set_message(name.to_string());
                let planned = done.changes.iter().find(|c| c.name == name);
                let old = planned
                    .and_then(|c| c.old_version.clone())
                    .or_else(|| before.get(name).cloned());
                let new = planned.and_then(|c| c.new_version.clone());
                crate::ui::line(
                    &pb,
                    crate::ui::install_line(verb, name, old.as_deref(), new.as_deref()),
                );
            }
            Event::Hook(h) => {
                pb.set_message(h.trim_end_matches("...").to_string());
                crate::ui::line(
                    &pb,
                    format!("{} {}", style("Running hook:").dim(), style(h).dim()),
                );
            }
            Event::Status(s) => {
                crate::txlog::line(s);
                pb.set_message(
                    s.trim_start_matches(":: ")
                        .trim_end_matches("...")
                        .to_string(),
                )
            }
            // Already shown in the plan (Warning / Held back / Reinstalling / Skipped).
            Event::Warning(w) if shown_in_plan(w) => {}
            Event::Warning(w) => {
                crate::ui::line(&pb, format!("{} {w}", style("warning:").yellow().bold()))
            }
            Event::Error(e) => {
                crate::ui::line(&pb, format!("{} {e}", style("error:").red().bold()));
                errors.push(e.to_string());
            }
            // pala's own stdbuf preload, refused by 32-bit hook programs:
            // harmless, and not the package's message.
            Event::Other(o) if is_stdbuf_noise(o) => {}
            // Install-script notes: wrapped at words, under the same indent.
            Event::Other(o) if !o.trim().is_empty() => {
                for l in crate::ui::wrap(o, crate::ui::width().saturating_sub(13)) {
                    crate::ui::line(&pb, format!("{:>12} {}", "", style(l).dim()))
                }
            }
            Event::Other(_) => {}
        }
    }
    drop(answers);
    let status = child.wait()?;
    if !status.success() {
        pb.finish_and_clear();
        let what = if step.is_remove() {
            "Removing"
        } else {
            "Installing"
        };
        eprintln!(
            "{} {what} {}",
            style("✗").red().bold(),
            style("failed").red()
        );
        bail!(
            "pacman {} exited with {status}{}",
            step.op.join(" "),
            errors.first().map(|e| format!(": {e}")).unwrap_or_default()
        );
    }
    pb.set_message(format!("{} packages", pb.position().max(total)));
    pb.finish();
    Ok(done)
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
        // Not every "up to date" is one: a failed database is unchanged too.
        let failed = errors
            .iter()
            .any(|e| crate::syncfail::failed_repo(e, &list) == Some(repo.as_str()));
        let unreached = !status.success()
            && errors.iter().any(|e| {
                crate::syncfail::failed_download(e).is_some_and(|(r, _)| r == repo.as_str())
            });
        let (mark, state) = if failed {
            (style("✗").red().bold(), style("failed").red())
        } else if unreached && !changed {
            (style("!").yellow().bold(), style("not updated").yellow())
        } else if changed {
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
        crate::syncfail::explain(&errors, &list, &sync_dir);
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

/// `ERROR: ld.so: object '/usr/lib/coreutils/libstdbuf.so' from LD_PRELOAD
/// cannot be preloaded (wrong ELF class: ELFCLASS64): ignored.`
fn is_stdbuf_noise(line: &str) -> bool {
    line.contains("libstdbuf.so") && line.contains("cannot be preloaded")
}

pub fn which(bin: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(bin).is_file()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hides_stdbuf_noise() {
        assert!(is_stdbuf_noise(
            "ERROR: ld.so: object '/usr/lib/coreutils/libstdbuf.so' from LD_PRELOAD \
             cannot be preloaded (wrong ELF class: ELFCLASS64): ignored."
        ));
        assert!(!is_stdbuf_noise("ERROR: something else"));
    }

    #[test]
    fn detects_pacman_questions() {
        let conflict = ":: a-1-1 and b-2-1 are in conflict (X). Remove b? [y/N] ";
        assert!(is_prompt(conflict));
        assert!(!is_final_question(conflict));
        assert!(is_prompt(":: Proceed with installation? [Y/n] "));
        assert!(is_echo(Some("y"), "y"));
        assert!(is_echo(Some(""), ""));
        assert!(!is_echo(Some("y"), "yes, Plasma restarts"));
        assert!(!is_echo(None, "y"));
        assert!(is_final_question(":: Proceed with installation? [Y/n] "));
        assert!(is_final_question(
            ":: Do you want to remove these packages? [Y/n] "
        ));
        assert!(is_prompt("Enter a number (default=1): "));
        assert!(!is_prompt("resolving dependencies..."));
    }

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
