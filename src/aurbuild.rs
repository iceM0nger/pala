//! Building AUR packages: clone or update each AUR git repo, show what
//! changed in the PKGBUILD since the last build, run makepkg as the user,
//! then install the packages with pacman, in pala's look.
//!
//! Build directories: ~/.cache/pala/aur/<pkgbase> (PALA_AUR_DIR overrides).
use crate::aur::{AurPlan, Build, base_url};
use crate::conf::PacConf;
use crate::exec::which;
use crate::plan::{self, Step};
use crate::vercmp::vercmp;
use anyhow::{Context, Result, bail};
use console::style;
use std::cmp::Ordering;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

/// `git diff` from the empty tree shows every file as new.
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
/// The commit of the PKGBUILD repo that was last built (and so reviewed).
const REVIEWED: &str = "refs/pala/reviewed";

pub fn root() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("PALA_AUR_DIR") {
        return Some(d.into());
    }
    Some(crate::theme::user_home()?.join(".cache/pala/aur"))
}

fn is_root() -> bool {
    // SAFETY: geteuid has no preconditions.
    unsafe { libc::geteuid() == 0 }
}

/// `program`, run as the person who ran pala (makepkg refuses root).
fn as_user(program: &str) -> Result<Command> {
    if !is_root() {
        return Ok(Command::new(program));
    }
    let Some(user) = std::env::var("SUDO_USER").ok().filter(|u| u != "root") else {
        bail!(
            "AUR packages are built as your user, never as root: \
             run pala as your user (it asks for sudo itself)"
        );
    };
    let mut c = Command::new("sudo");
    c.args(["-H", "-u", &user, "--", program]);
    Ok(c)
}

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    let out = as_user("git")?
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .output()
        .context("failed to run git")?;
    if !out.status.success() {
        bail!(
            "git {} failed in {}: {}",
            args.join(" "),
            dir.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn dir_of(b: &Build) -> Result<PathBuf> {
    Ok(root()
        .context("cannot find your home directory")?
        .join(&b.base))
}

/// Clone, or update, the AUR git repo of every build.
pub fn fetch(plan: &AurPlan) -> Result<()> {
    if !which("git") {
        bail!("git is needed for AUR packages: sudo pacman -S git");
    }
    let root = root().context("cannot find your home directory")?;
    as_user("mkdir")?.arg("-p").arg(&root).status()?;
    let sp = crate::ui::spinner("Downloading PKGBUILDs...");
    for b in &plan.builds {
        sp.set_message(format!("Downloading PKGBUILDs... {}", b.base));
        let dir = root.join(&b.base);
        if dir.join(".git").is_dir() {
            git(&dir, &["fetch", "-q", "origin"])?;
            git(&dir, &["reset", "-q", "--hard", "origin/master"])?;
        } else {
            let status = as_user("git")?
                .args(["clone", "-q", &format!("{}/{}.git", base_url(), b.base)])
                .arg(&dir)
                .env("GIT_TERMINAL_PROMPT", "0")
                .stdin(Stdio::null())
                .status()
                .context("failed to run git")?;
            if !status.success() {
                bail!("could not download the PKGBUILD of {}", b.base);
            }
        }
        if !dir.join("PKGBUILD").is_file() {
            bail!("{} has no PKGBUILD on the AUR", b.base);
        }
    }
    sp.finish_and_clear();
    Ok(())
}

#[derive(Debug, PartialEq)]
enum Review {
    /// Never built by pala: everything is new.
    New,
    /// Built before at this commit.
    Changed(String),
    Same,
}

fn review_state(dir: &Path) -> Result<Review> {
    let head = git(dir, &["rev-parse", "HEAD"])?;
    Ok(match git(dir, &["rev-parse", "--verify", "-q", REVIEWED]) {
        Ok(r) if r == head => Review::Same,
        Ok(r) => Review::Changed(r),
        Err(_) => Review::New,
    })
}

fn show_diff(dir: &Path, from: &str) -> Result<()> {
    let mut g = as_user("git")?;
    g.arg("-C").arg(dir).args([
        "--no-pager",
        "diff",
        "--color=always",
        from,
        "HEAD",
        "--",
        ".",
        ":(exclude).SRCINFO",
    ]);
    if !which("less") {
        g.status()?;
        return Ok(());
    }
    let mut child = g.stdout(Stdio::piped()).spawn()?;
    let out = child.stdout.take().context("no git output")?;
    as_user("less")?.arg("-RFX").stdin(out).status()?;
    child.wait()?;
    Ok(())
}

/// List the PKGBUILDs, show the changes of the new or changed ones, and ask
/// whether to build. false: the user said no.
pub fn review(plan: &AurPlan, assume_yes: bool) -> Result<bool> {
    let mut states = Vec::new();
    for b in &plan.builds {
        let dir = dir_of(b)?;
        states.push((b, review_state(&dir)?, dir));
    }
    let width = plan.builds.iter().map(|b| b.base.len()).max().unwrap_or(0);
    println!(
        "\n{} {}",
        style("::").blue().bold(),
        style("PKGBUILDs").bold()
    );
    for (b, state, _) in &states {
        let what = match state {
            Review::New => style("new: never built by pala").yellow(),
            Review::Changed(_) => style("changed since your last build").yellow(),
            Review::Same => style("unchanged since your last build").green(),
        };
        println!("   {:<width$}  {what}", b.base);
    }
    let to_show: Vec<_> = states
        .iter()
        .filter(|(_, s, _)| *s != Review::Same)
        .collect();
    if to_show.is_empty() {
        return Ok(true);
    }
    if assume_yes {
        println!(
            "{}",
            style("   review skipped (--noconfirm): AUR PKGBUILDs are scripts anyone can upload")
                .dim()
        );
        return Ok(true);
    }
    if crate::ui::confirm("Review the changes now?")? {
        for (b, state, dir) in to_show {
            let from = match state {
                Review::Changed(r) => r.as_str(),
                _ => EMPTY_TREE,
            };
            println!(
                "\n{} {} {}",
                style("──").cyan(),
                style(&b.base).bold(),
                style(if from == EMPTY_TREE {
                    "(all files)"
                } else {
                    "(changes since your last build)"
                })
                .dim()
            );
            show_diff(dir, from)?;
        }
    }
    let n = plan.builds.len();
    Ok(crate::ui::confirm(&format!(
        "Build {n} AUR package{}?",
        if n == 1 { "" } else { "s" }
    ))?)
}

fn elapsed(start: Instant) -> String {
    let s = start.elapsed().as_secs();
    if s >= 60 {
        format!("{}m {:02}s", s / 60, s % 60)
    } else {
        format!("{s}s")
    }
}

fn shorten(line: &str, max: usize) -> String {
    let line = line.trim();
    if line.chars().count() <= max {
        line.to_string()
    } else {
        let cut: String = line.chars().take(max - 1).collect();
        format!("{cut}…")
    }
}

/// makepkg as the user, in `dir`, in a login environment: sudo resets PATH,
/// and builds need what /etc/profile adds to it (`/usr/bin/core_perl` for
/// pod2man, for example), as they have when you run makepkg yourself.
fn makepkg(dir: &Path, args: &[&str]) -> Result<Command> {
    let mut c = as_user("bash")?;
    c.args([
        "-lc",
        // Arch's perl scripts dirs too, in case the profile skipped them.
        r#"for d in /usr/bin/site_perl /usr/bin/vendor_perl /usr/bin/core_perl; do
             [ -d "$d" ] && case ":$PATH:" in *":$d:"*) ;; *) PATH="$PATH:$d" ;; esac
           done
           export PATH
           cd "$1" && shift && exec makepkg "$@""#,
        "pala-makepkg",
    ])
    .arg(dir)
    .args(args);
    Ok(c)
}

/// makepkg as the user, with a spinner showing its last line. Returns the
/// package files to install.
fn build(b: &Build) -> Result<Vec<String>> {
    if !which("makepkg") {
        bail!("makepkg is missing: sudo pacman -S --needed base-devel");
    }
    let dir = dir_of(b)?;
    let log_path = std::env::temp_dir().join(format!("pala-build-{}.log", b.base));
    let mut log = std::fs::File::create(&log_path)
        .with_context(|| format!("cannot write {}", log_path.display()))?;
    println!(
        "{}",
        crate::ui::install_line("building", &b.base, None, Some(&b.version))
    );
    let start = Instant::now();
    let sp = crate::ui::spinner(&format!("Building {}...", b.base));
    // -d: pala installed the dependencies itself; some (a newer repo
    // package the old installed one blocks) only go in with the result.
    let mut child = makepkg(
        &dir,
        &[
            "-f",
            "-C",
            "-d",
            "--noconfirm",
            "--noprogressbar",
            "--nocolor",
        ],
    )?
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
    .context("failed to run makepkg")?;
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    for pipe in [
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn std::io::Read + Send>),
    ]
    .into_iter()
    .flatten()
    {
        let tx = tx.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(pipe).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
    }
    drop(tx);
    let mut tail: std::collections::VecDeque<String> = std::collections::VecDeque::new();
    for line in rx {
        let _ = writeln!(log, "{line}");
        if !line.trim().is_empty() {
            sp.set_message(format!(
                "Building {} {} {}",
                b.base,
                style("·").dim(),
                style(shorten(&line, 70)).dim()
            ));
        }
        tail.push_back(line);
        if tail.len() > 25 {
            tail.pop_front();
        }
    }
    let status = child.wait()?;
    sp.finish_and_clear();
    if !status.success() {
        for l in &tail {
            println!("   {}", style(l).dim());
        }
        if let Some(key) = tail.iter().find_map(|l| {
            l.split("unknown public key ")
                .nth(1)
                .map(|k| k.trim().trim_end_matches(')').to_string())
        }) {
            println!(
                "   {} import the signing key, then try again: gpg --recv-keys {key}",
                style("hint:").cyan().bold()
            );
        }
        bail!(
            "building {} failed (full log: {})",
            b.base,
            log_path.display()
        );
    }
    let out = makepkg(&dir, &["--packagelist"])?
        .stderr(Stdio::null())
        .output()
        .context("failed to run makepkg --packagelist")?;
    let files: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|p| b.pkgs.contains(&crate::hook::package_name(p)))
        .filter(|p| Path::new(p).is_file())
        .map(str::to_string)
        .collect();
    let missing: Vec<&String> = b
        .pkgs
        .iter()
        .filter(|n| !files.iter().any(|f| &crate::hook::package_name(f) == *n))
        .collect();
    if !missing.is_empty() {
        bail!("makepkg built {} but not {missing:?}", b.base);
    }
    // Next time, show only what changed after this build.
    let _ = git(&dir, &["update-ref", REVIEWED, "HEAD"]);
    println!(
        "{} {} {} {}",
        style("✔").green().bold(),
        style("Built").green(),
        style(&b.base).bold(),
        style(format!("in {}", elapsed(start))).dim()
    );
    Ok(files)
}

/// Package files from the cache for `plan.with`: repo packages that only go
/// in together with the AUR packages (`audit` with `lib32-audit`).
fn with_files(plan: &AurPlan, conf: &PacConf) -> Result<Vec<String>> {
    let installed = crate::pacman::installed_versions()?;
    let sync = crate::pacman::sync_versions();
    let mut changes = Vec::new();
    for name in &plan.with {
        let (Some(old), Some((_, new))) = (installed.get(name), sync.get(name)) else {
            continue;
        };
        // Upgraded by the repo step meanwhile.
        if vercmp(new, old) != Ordering::Greater {
            continue;
        }
        let step = plan::plan_step(conf, vec!["-S".into(), "-dd".into()], vec![name.clone()])?;
        changes.extend(step.changes);
    }
    crate::download::fetch(&changes.iter().collect::<Vec<_>>(), conf)?;
    Ok(changes
        .iter()
        .filter_map(|c| conf.cached(c.filename()?))
        .map(|p| p.display().to_string())
        .collect())
}

fn install(conf: &PacConf, files: Vec<String>, assume_yes: bool) -> Result<Step> {
    let step = plan::plan_step(conf, vec!["-U".into()], files)?;
    crate::exec::run_step(&step, assume_yes)
}

/// Build everything in order and install it. Returns the pacman steps that
/// ran (for history), and the error that stopped it, if any.
pub fn build_all(
    plan: &AurPlan,
    conf: &PacConf,
    assume_yes: bool,
) -> (Vec<Step>, Option<anyhow::Error>) {
    let mut done = Vec::new();
    let mut files = Vec::new();
    // A failed build does not stop the others: what does not need it is
    // still built and installed.
    let mut failed: Vec<String> = Vec::new();
    println!();
    for b in &plan.builds {
        if let Some(dep) = b.needs.iter().find(|d| failed.contains(d)) {
            println!(
                "{} {} {}",
                style("✗").red().bold(),
                style(&b.base).bold(),
                style(format!("skipped: it needs {dep}, which failed")).dim()
            );
            failed.push(b.base.clone());
            continue;
        }
        let built = match build(b) {
            Ok(f) => f,
            Err(e) => {
                println!(
                    "{} {}",
                    style("✗").red().bold(),
                    style(format!("{e:#}")).red()
                );
                failed.push(b.base.clone());
                continue;
            }
        };
        if b.needed_by_later {
            match install(conf, built, assume_yes) {
                Ok(s) => done.push(s),
                Err(e) => return (done, Some(e)),
            }
        } else {
            files.extend(built);
        }
    }
    // Repo packages that go in with the AUR ones: only when every build
    // worked (installed alone, they would break the old AUR package).
    if failed.is_empty() {
        match with_files(plan, conf) {
            Ok(w) => files.extend(w),
            Err(e) => return (done, Some(e)),
        }
    }
    if !files.is_empty() {
        match install(conf, files, assume_yes) {
            Ok(s) => done.push(s),
            Err(e) => return (done, Some(e)),
        }
    }
    // New AUR dependencies: installed as dependencies, not explicitly.
    let deps: Vec<&str> = plan
        .changes
        .iter()
        .filter(|c| c.action == crate::plan::Action::Install && !plan.explicit.contains(&c.name))
        .map(|c| c.name.as_str())
        .collect();
    if !deps.is_empty() {
        let _ = crate::pacman::command()
            .args(["-D", "--asdeps", "--"])
            .args(&deps)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .env(crate::hook::OWN_TX, "1")
            .status();
    }
    let err = (!failed.is_empty()).then(|| {
        anyhow::anyhow!(
            "not built: {} (the rest is installed); fix the cause and run pala -Syu again",
            failed.join(", ")
        )
    });
    (done, err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortens_build_lines() {
        assert_eq!(shorten("  short  ", 10), "short");
        assert_eq!(shorten("abcdefghijkl", 5), "abcd…");
    }
}
