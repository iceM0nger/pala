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

/// The text files of an AUR repo at `rev` (name, text); big or binary
/// files are left out: makepkg only runs the scripts.
fn repo_files(dir: &Path, rev: &str) -> Result<Vec<(String, String)>> {
    let list = git(dir, &["ls-tree", "-r", "-l", rev])?;
    let mut out = Vec::new();
    for line in list.lines() {
        // <mode> blob <hash> <size>\t<path>
        let Some((meta, path)) = line.split_once('\t') else {
            continue;
        };
        let mut f = meta.split_whitespace();
        let (kind, size) = (f.nth(1), f.nth(1).and_then(|s| s.parse::<u64>().ok()));
        if kind != Some("blob") || size.is_none_or(|s| s > 512 * 1024) {
            continue;
        }
        if let Ok(text) = git(dir, &["show", &format!("{rev}:{path}")]) {
            out.push((path.to_string(), text));
        }
    }
    Ok(out)
}

/// The people behind each AUR package: maintainer, submitter, co-maintainers.
fn people(names: &[String]) -> std::collections::HashMap<String, Vec<String>> {
    crate::aur::info(names)
        .unwrap_or_default()
        .into_iter()
        .map(|(n, p)| {
            let mut v: Vec<String> = p.maintainer.into_iter().chain(p.submitter).collect();
            v.extend(p.co_maintainers);
            v.sort();
            v.dedup();
            (n, v)
        })
        .collect()
}

/// Check the downloaded PKGBUILDs for malware before anything is built.
/// false: stop (the user said no, or a warning with --noconfirm).
pub fn check(plan: &AurPlan, assume_yes: bool) -> Result<bool> {
    use crate::aurscan::{self, Level};
    if !crate::settings::settings().aur_check {
        return Ok(true);
    }
    let intel = aurscan::intel();
    let names: Vec<String> = plan.builds.iter().flat_map(|b| b.pkgs.clone()).collect();
    let who = people(&names);
    let mut checked = Vec::new();
    for b in &plan.builds {
        let dir = dir_of(b)?;
        let files = repo_files(&dir, "HEAD")?;
        let previous = match review_state(&dir)? {
            Review::Changed(r) => repo_files(&dir, &r).ok(),
            _ => None,
        };
        let mut ppl: Vec<String> = b
            .pkgs
            .iter()
            .flat_map(|p| who.get(p).cloned().unwrap_or_default())
            .collect();
        ppl.sort();
        ppl.dedup();
        checked.push(aurscan::Checked {
            base: b.base.clone(),
            findings: aurscan::scan(&b.pkgs, &ppl, &files, previous.as_deref(), intel),
        });
    }
    aurscan::print_report(&checked);
    let skip = aurscan::skipped();
    let go = match aurscan::worst(&checked) {
        Some(Level::Block) if !skip => bail!(
            "not building: an AUR package looks malicious (above). Report it on its AUR page; \
             if you read the files and trust them anyway, add {}",
            aurscan::SKIP_FLAG
        ),
        Some(Level::Warn) if !skip => {
            if assume_yes {
                println!(
                    "{}",
                    style(format!(
                        "   stopped: --noconfirm answers no. Read the lines above, then run again \
                         with {} if they are fine",
                        aurscan::SKIP_FLAG
                    ))
                    .yellow()
                );
                false
            } else {
                crate::ui::confirm_no("Build anyway?")?
            }
        }
        Some(Level::Block | Level::Warn) => {
            println!(
                "{}",
                style(format!("   {} given: building anyway", aurscan::SKIP_FLAG)).yellow()
            );
            true
        }
        _ => true,
    };
    if go {
        let risky = matches!(aurscan::worst(&checked), Some(Level::Block | Level::Warn));
        aurscan::remember(&checked, risky);
    }
    Ok(go)
}

/// `pala aur-check`: check installed AUR packages (or the ones named) the
/// same way, from their last build in pala's cache, or the AUR's current
/// files. Exit 1 when anything needs a look.
pub fn check_installed(names: &[String]) -> Result<()> {
    use crate::aurscan::{self, Level};
    let names: Vec<String> = if names.is_empty() {
        crate::aur::foreign()?.into_iter().map(|(n, _)| n).collect()
    } else {
        names.to_vec()
    };
    if names.is_empty() {
        println!("No AUR packages installed.");
        return Ok(());
    }
    let intel = aurscan::intel();
    let sp = crate::ui::spinner("Checking AUR packages...");
    let info = crate::aur::info(&names).unwrap_or_default();
    let who = people(&names);
    let mut bases: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for n in &names {
        let base = info.get(n).map_or(n.clone(), |p| p.package_base.clone());
        bases.entry(base).or_default().push(n.clone());
    }
    let agent = ureq::AgentBuilder::new()
        .timeout(std::time::Duration::from_secs(20))
        .build();
    let plain = |base: &str, file: &str| -> Option<String> {
        agent
            .get(&format!("{}/cgit/aur.git/plain/{file}", base_url()))
            .query("h", base)
            .call()
            .ok()?
            .into_string()
            .ok()
    };
    let mut checked = Vec::new();
    let mut gone = Vec::new();
    for (base, pkgs) in &bases {
        sp.set_message(format!("Checking AUR packages... {base}"));
        let local = root()
            .map(|r| r.join(base))
            .filter(|d| d.join(".git").is_dir());
        let files = match local.and_then(|d| repo_files(&d, "HEAD").ok()) {
            Some(f) => f,
            None if !pkgs.iter().any(|p| info.contains_key(p)) => {
                gone.push(base.clone());
                Vec::new()
            }
            None => {
                let mut f = Vec::new();
                for name in ["PKGBUILD", ".SRCINFO"] {
                    if let Some(t) = plain(base, name) {
                        f.push((name.to_string(), t));
                    }
                }
                let installs: Vec<String> = f
                    .iter()
                    .filter(|(n, _)| n == ".SRCINFO")
                    .flat_map(|(_, t)| {
                        t.lines()
                            .filter_map(|l| l.trim().strip_prefix("install = ").map(str::to_string))
                            .collect::<Vec<_>>()
                    })
                    .collect();
                for i in installs {
                    if let Some(t) = plain(base, &i) {
                        f.push((i, t));
                    }
                }
                f
            }
        };
        let mut ppl: Vec<String> = pkgs
            .iter()
            .flat_map(|p| who.get(p).cloned().unwrap_or_default())
            .collect();
        ppl.sort();
        ppl.dedup();
        checked.push(aurscan::Checked {
            base: base.clone(),
            findings: aurscan::scan(pkgs, &ppl, &files, None, intel),
        });
    }
    sp.finish_and_clear();
    aurscan::print_report(&checked);
    if !gone.is_empty() {
        println!(
            "   {}",
            style(format!(
                "not on the AUR any more (only the name lists were checked): {}",
                gone.join(" ")
            ))
            .dim()
        );
    }
    println!("   {}", style(format!("lists: {}", intel.source)).dim());
    if is_root() {
        crate::aurscan::forensic();
    } else if crate::exec::which("aur-malware-check") {
        println!(
            "   {}",
            style("run it with sudo to also let aur-malware-check look at the system").dim()
        );
    }
    if matches!(aurscan::worst(&checked), Some(Level::Warn | Level::Block)) {
        std::process::exit(1);
    }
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

/// Carries the terminal's environment file to the root pala (see
/// `save_user_env`).
pub const USER_ENV: &str = "PALA_USER_ENV";

fn shell_quote(v: &str) -> String {
    format!("'{}'", v.replace('\'', r"'\''"))
}

fn is_name(k: &str) -> bool {
    let mut c = k.chars();
    c.next()
        .is_some_and(|f| f.is_ascii_alphabetic() || f == '_')
        && c.all(|x| x.is_ascii_alphanumeric() || x == '_')
}

/// The environment as `export K='v'` lines, without what bash keeps
/// read-only or what belongs to sudo and pala itself.
pub fn env_script(vars: impl IntoIterator<Item = (String, String)>) -> String {
    const SKIP: &[&str] = &[
        "_",
        "SHELLOPTS",
        "BASHOPTS",
        "BASH_VERSINFO",
        "EUID",
        "UID",
        "PPID",
        "BASHPID",
    ];
    vars.into_iter()
        .filter(|(k, _)| is_name(k) && !SKIP.contains(&k.as_str()))
        .filter(|(k, _)| !k.starts_with("SUDO_") && !k.starts_with("PALA_"))
        .map(|(k, v)| format!("export {k}={}\n", shell_quote(&v)))
        .collect()
}

/// Before pala re-runs itself through sudo (which drops the environment),
/// save the terminal's environment for the AUR builds, so makepkg sees what
/// it sees when you run it yourself (or through paru/yay). Readable only by
/// you; removed when pala ends.
pub fn save_user_env() -> Option<PathBuf> {
    use std::os::unix::fs::OpenOptionsExt;
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|d| d.is_dir())
        .unwrap_or_else(std::env::temp_dir);
    let path = dir.join(format!("pala-env-{}", std::process::id()));
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .ok()?;
    f.write_all(env_script(std::env::vars()).as_bytes()).ok()?;
    Some(path)
}

/// Remove the saved environment (run by the root pala at the end).
pub fn drop_user_env() {
    if let Some(p) = std::env::var_os(USER_ENV) {
        let p = PathBuf::from(p);
        if p.file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("pala-env-"))
        {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// makepkg as the user, in `dir`, in a login environment: sudo resets PATH,
/// and builds need what /etc/profile adds to it (`/usr/bin/core_perl` for
/// pod2man, for example), as they have when you run makepkg yourself.
fn makepkg(dir: &Path, args: &[&str]) -> Result<Command> {
    // Arch's perl script dirs (pod2man ...), in case nothing added them.
    const PERL: &str = r#"for d in /usr/bin/site_perl /usr/bin/vendor_perl /usr/bin/core_perl; do
             [ -d "$d" ] && case ":$PATH:" in *":$d:"*) ;; *) PATH="$PATH:$d" ;; esac
           done
           export PATH"#;
    let mut c = as_user("bash")?;
    let saved = std::env::var_os(USER_ENV)
        .map(PathBuf::from)
        .filter(|p| p.is_file());
    match saved {
        // The environment of the terminal pala was started from.
        Some(file) => c
            .args([
                "--noprofile",
                "--norc",
                "-c",
                &format!(
                    r#"set -a; . "$1"; set +a
           {PERL}
           cd "$2" && shift 2 && exec makepkg "$@""#
                ),
                "pala-makepkg",
            ])
            .arg(file),
        // No saved environment (pala started as root): a login shell.
        None => c.args([
            "-lc",
            &format!(
                r#"{PERL}
           cd "$1" && shift && exec makepkg "$@""#
            ),
            "pala-makepkg",
        ]),
    };
    c.arg(dir).args(args);
    Ok(c)
}

/// Programs a failed build could not find, from its last lines:
/// meson's `Program or command 'pod2man' not found`, a shell's
/// `pod2man: command not found` or `command not found: pod2man`.
pub fn missing_programs(lines: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for l in lines {
        let found = l
            .split("Program or command '")
            .nth(1)
            .and_then(|r| r.split('\'').next())
            .or_else(|| l.split("command not found: ").nth(1).map(str::trim))
            .or_else(|| {
                l.strip_suffix(": command not found")
                    .and_then(|r| r.rsplit([' ', ':']).next())
            });
        if let Some(p) = found
            .map(str::trim)
            .filter(|p| !p.is_empty() && !p.contains(' '))
            && !out.iter().any(|o| o == p)
        {
            out.push(p.to_string());
        }
    }
    out
}

/// The repo package with a program of that name: `pacman -Fq`.
fn package_with(program: &str) -> Option<String> {
    let out = crate::pacman::command()
        .args(["-Fq", "--", &format!("/usr/bin/{program}")])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let first = String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()?
        .to_string();
    Some(first.rsplit('/').next().unwrap_or(&first).to_string())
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
    let header = crate::ui::install_line("building", &b.base, None, Some(&b.version));
    println!("{header}");
    crate::txlog::section(&format!("makepkg {} {}", b.base, b.version));
    let start = Instant::now();
    let sp = crate::ui::spinner(&format!("Building {}...", b.base));
    // -d: pala installed the dependencies itself; some (a newer repo
    // package the old installed one blocks) only go in with the result.
    let mut args = vec![
        "-f",
        "-C",
        "-d",
        "--noconfirm",
        "--noprogressbar",
        "--nocolor",
    ];
    // `check = no` in pala.conf: skip the package's test suite.
    if !crate::settings::settings().check {
        args.push("--nocheck");
    }
    let mut child = makepkg(&dir, &args)?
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
        crate::txlog::line(&line);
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
        let tail_lines: Vec<String> = tail.iter().cloned().collect();
        for program in missing_programs(&tail_lines) {
            let hint = match package_with(&program) {
                Some(pkg) => format!(
                    "{program} is missing: it comes with {pkg} (sudo pacman -S {pkg}), \
                     then run pala again"
                ),
                None => format!(
                    "{program} is missing: find its package with pacman -F {program} \
                     (after sudo pacman -Fy)"
                ),
            };
            println!("   {} {hint}", style("hint:").cyan().bold());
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
    if failed.is_empty() {
        build_only_leftovers(plan);
    }
    let err = (!failed.is_empty()).then(|| {
        anyhow::anyhow!(
            "not built: {} (the rest is installed); fix the cause and run pala -Syu again",
            failed.join(", ")
        )
    });
    (done, err)
}

/// The build-only dependencies (make and check) pala installed for these
/// builds: removed with `remove_makedeps = yes`, otherwise named with the
/// command that removes them.
fn build_only_leftovers(plan: &AurPlan) {
    if plan.build_only.is_empty() {
        return;
    }
    let installed = crate::pacman::installed_versions().unwrap_or_default();
    let present: Vec<&str> = plan
        .build_only
        .iter()
        .map(String::as_str)
        .filter(|n| installed.contains_key(*n))
        .collect();
    if present.is_empty() {
        return;
    }
    let mark = style("::").blue().bold();
    if !crate::settings::settings().remove_makedeps {
        println!("{mark} Only needed for the build, still installed:");
        for l in crate::ui::wrap(&present.join(" "), crate::ui::width().saturating_sub(3)) {
            println!("   {}", style(l).bold());
        }
        // The command stays on one line, however long: it is there to copy.
        println!("   {}", style("remove them with:").dim());
        println!(
            "   {}",
            style(format!("pala -Rns {}", present.join(" "))).dim()
        );
        println!(
            "   {}",
            style("or set remove_makedeps = yes in pala.conf").dim()
        );
        return;
    }
    // One at a time: a package something else needs stays, the rest go.
    let mut removed: Vec<&str> = Vec::new();
    let mut kept: Vec<&str> = Vec::new();
    for name in present {
        let ok = crate::pacman::command()
            .args(["-Rns", "--noconfirm", "--", name])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            removed.push(name);
        } else {
            kept.push(name);
        }
    }
    if !removed.is_empty() {
        println!(
            "{mark} Removed build-only dependencies: {}",
            style(removed.join(" ")).bold()
        );
    }
    if !kept.is_empty() {
        println!(
            "{mark} Kept (something still needs them): {}",
            style(kept.join(" ")).bold()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_missing_programs() {
        let lines: Vec<String> = [
            "PCSC/meson.build:253:2: ERROR: Program or command 'pod2man' not found or not executable",
            "./configure: line 12: autoreconf: command not found",
            "zsh: command not found: yasm",
            "nothing here",
            "ERROR: Program or command 'pod2man' not found or not executable",
        ]
        .map(String::from)
        .into();
        assert_eq!(
            missing_programs(&lines),
            vec!["pod2man", "autoreconf", "yasm"]
        );
    }

    #[test]
    fn saves_environment_as_shell() {
        let s = env_script([
            ("PATH".to_string(), "/usr/bin:/x y".to_string()),
            ("Q".to_string(), "it's".to_string()),
            ("SHELLOPTS".to_string(), "x".to_string()),
            ("SUDO_USER".to_string(), "me".to_string()),
            ("BAD-NAME".to_string(), "x".to_string()),
        ]);
        assert_eq!(s, "export PATH='/usr/bin:/x y'\nexport Q='it'\\''s'\n");
    }

    #[test]
    fn shortens_build_lines() {
        assert_eq!(shorten("  short  ", 10), "short");
        assert_eq!(shorten("abcdefghijkl", 5), "abcd…");
    }
}
