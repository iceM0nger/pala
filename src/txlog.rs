//! A plain-text log of everything a run printed: pacman's lines, hook
//! output, AUR build output, Flatpak. Lines go by fast (a build shows only
//! its latest line), so the whole run is kept in /var/log/pala/last.log
//! (the run before in previous.log), shown with `pala log`, and opened in a
//! window at the end (yad, which searches with Ctrl+F, or zenity) when `-z`
//! or `popup` in pala.conf asks for it.
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;

use anyhow::{Result, bail};

const DIR: &str = "/var/log/pala";

struct Log {
    file: std::fs::File,
    lines: usize,
}

static LOG: Mutex<Option<Log>> = Mutex::new(None);
/// `-z` / `--zenity` on the command line: show the window for this run.
static ASKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Take pala's own `-z` out of the arguments (pacman has no `-z`): alone,
/// as `--zenity`, or in a group like `-Syuz`. Sets the window for this run.
pub fn take_flag(raw: Vec<String>) -> Vec<String> {
    let mut out = Vec::with_capacity(raw.len());
    let mut rest = false;
    for a in raw {
        if rest || a == "--" {
            rest = true;
            out.push(a);
            continue;
        }
        if a == "--zenity" {
            ASKED.store(true, std::sync::atomic::Ordering::Relaxed);
            continue;
        }
        if a.len() > 1 && a.starts_with('-') && !a.starts_with("--") && a.contains('z') {
            ASKED.store(true, std::sync::atomic::Ordering::Relaxed);
            let kept: String = a.chars().filter(|&c| c != 'z').collect();
            if kept != "-" {
                out.push(kept);
            }
            continue;
        }
        out.push(a);
    }
    out
}

/// Set when opening failed: don't try again on every line.
static BROKEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn dir() -> PathBuf {
    std::env::var_os("PALA_LOG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(DIR))
}

pub fn last() -> PathBuf {
    dir().join("last.log")
}

pub fn previous() -> PathBuf {
    dir().join("previous.log")
}

fn is_root() -> bool {
    // SAFETY: geteuid has no preconditions.
    unsafe { libc::geteuid() == 0 }
}

/// Opened with the first line, so runs that print nothing (`Nothing to
/// do`, searches) leave the last log alone.
fn open() -> Option<Log> {
    if !is_root() && std::env::var_os("PALA_LOG_DIR").is_none() {
        return None;
    }
    let dir = dir();
    std::fs::create_dir_all(&dir).ok()?;
    let _ = std::fs::rename(last(), previous());
    let mut file = std::fs::File::create(last()).ok()?;
    let args: Vec<String> = std::env::args().skip(1).collect();
    let _ = writeln!(
        file,
        "pala {}    {}\n",
        args.join(" "),
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S")
    );
    Some(Log { file, lines: 0 })
}

/// Without terminal colors and cursor codes.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            if chars.peek() == Some(&'[') {
                chars.next();
                // parameters, then one final letter
                for c in chars.by_ref() {
                    if c.is_ascii_alphabetic() || c == '~' {
                        break;
                    }
                }
            }
            continue;
        }
        if c == '\r' {
            continue;
        }
        out.push(c);
    }
    out
}

/// One line of output, as it was shown (or would have been).
pub fn line(text: impl AsRef<str>) {
    if BROKEN.load(std::sync::atomic::Ordering::Relaxed) {
        return;
    }
    let Ok(mut guard) = LOG.lock() else { return };
    if guard.is_none() {
        match open() {
            Some(l) => *guard = Some(l),
            None => {
                BROKEN.store(true, std::sync::atomic::Ordering::Relaxed);
                return;
            }
        }
    }
    if let Some(log) = guard.as_mut() {
        let _ = writeln!(log.file, "{}", plain(text.as_ref()));
        log.lines += 1;
    }
}

/// A heading between the parts of a run: `== Building foo ==`.
pub fn section(title: &str) {
    line("");
    line(format!("== {title} =="));
}

/// Close the log and, when `popup` asks for it, show it in a window.
/// Whether this run ends with the window: `-z`, or `popup` in pala.conf,
/// and something was written.
pub fn wants_window(ok: bool) -> bool {
    let popup = crate::settings::settings().popup;
    let written = LOG
        .lock()
        .ok()
        .is_some_and(|g| g.as_ref().is_some_and(|l| l.lines > 0));
    written
        && (ASKED.load(std::sync::atomic::Ordering::Relaxed)
            || match popup {
                crate::settings::Popup::Never => false,
                crate::settings::Popup::Errors => !ok,
                crate::settings::Popup::Always => true,
            })
}

pub fn finish(ok: bool) {
    let show = wants_window(ok);
    let written = match LOG.lock() {
        Ok(mut g) => match g.take() {
            Some(mut log) => {
                let _ = writeln!(
                    log.file,
                    "\n{}",
                    if ok { "== finished ==" } else { "== failed ==" }
                );
                log.lines > 0
            }
            None => false,
        },
        Err(_) => false,
    };
    // Closed: later lines must not start a new log over this one.
    BROKEN.store(true, std::sync::atomic::Ordering::Relaxed);
    if written && show {
        let title = if ok { "pala: finished" } else { "pala: failed" };
        if let Err(e) = window(&last(), title, false) {
            crate::ui::warn(format!("cannot show the log window: {e:#}"));
        }
    }
}

/// The value of `key` in the environment pala saved before sudo
/// (`export K='v'` lines).
fn saved_var(key: &str) -> Option<String> {
    let file = std::env::var_os(crate::aurbuild::USER_ENV)?;
    let text = std::fs::read_to_string(file).ok()?;
    let prefix = format!("export {key}=");
    let raw = text.lines().find_map(|l| l.strip_prefix(&prefix))?;
    Some(unquote(raw))
}

/// Undo `'it'\''s'` shell quoting.
fn unquote(raw: &str) -> String {
    raw.replace(r"'\''", "\u{0}")
        .trim_matches('\'')
        .replace('\u{0}', "'")
}

/// The program for the window: yad (Ctrl+F searches, Ctrl+G finds the
/// next match), else zenity (no search).
pub fn viewer() -> Option<&'static str> {
    ["yad", "zenity"]
        .into_iter()
        .find(|p| crate::exec::which(p))
}

/// Open `file` in a text window (yad or zenity), on your desktop and as you
/// (not root), without waiting for it unless `wait`.
pub fn window(file: &Path, title: &str, wait: bool) -> Result<()> {
    let Some(program) = viewer() else {
        bail!("neither yad nor zenity is installed (sudo pacman -S yad)");
    };
    // `window_theme`: GTK 3 reads GTK_THEME, zenity 4 (libadwaita) the
    // color scheme variable; "system" leaves both to the desktop.
    let theme: &[(&str, &str)] = match crate::settings::settings().window_theme {
        crate::settings::WindowTheme::Dark => &[
            ("GTK_THEME", "Adwaita:dark"),
            ("ADW_DEBUG_COLOR_SCHEME", "prefer-dark"),
        ],
        crate::settings::WindowTheme::Light => &[
            ("GTK_THEME", "Adwaita"),
            ("ADW_DEBUG_COLOR_SCHEME", "prefer-light"),
        ],
        crate::settings::WindowTheme::System => &[],
    };
    let mut cmd = match std::env::var("SUDO_USER").ok().filter(|u| u != "root") {
        Some(user) if is_root() => {
            let mut c = Command::new("sudo");
            c.args(["-u", &user, "--", "env"]);
            for (k, v) in theme {
                c.arg(format!("{k}={v}"));
            }
            for key in [
                "DISPLAY",
                "WAYLAND_DISPLAY",
                "XAUTHORITY",
                "XDG_RUNTIME_DIR",
                "DBUS_SESSION_BUS_ADDRESS",
                "XDG_CURRENT_DESKTOP",
                "LANG",
            ] {
                if let Some(v) = saved_var(key).or_else(|| std::env::var(key).ok()) {
                    c.arg(format!("{key}={v}"));
                }
            }
            c.arg(program);
            c
        }
        _ => {
            let mut c = Command::new(program);
            c.envs(theme.iter().copied());
            c
        }
    };
    cmd.args(["--text-info", "--width=1000", "--height=700"])
        .arg(format!("--title={title}"))
        .arg(format!("--filename={}", file.display()));
    if program == "yad" {
        // --tail: open at the end, where the run finished
        cmd.args(["--fontname=monospace 10", "--tail", "--button=Close:0"]);
    } else {
        cmd.arg("--font=monospace 10");
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if wait {
        cmd.status()?;
    } else {
        use std::os::unix::process::CommandExt;
        // its own process group: Ctrl-C in the terminal leaves it open
        cmd.process_group(0).spawn()?;
    }
    Ok(())
}

/// `pala log`: the last run's output in a pager (or the window with
/// `--window`, the run before with `--previous`).
pub fn show(previous_run: bool, in_window: bool) -> Result<()> {
    let file = if previous_run { previous() } else { last() };
    if !file.is_file() {
        bail!(
            "no log yet: {} is written by the next transaction",
            file.display()
        );
    }
    if in_window {
        return window(&file, "pala log", false);
    }
    if console::Term::stdout().is_term() && crate::exec::which("less") {
        Command::new("less")
            .args(["-R", "+G"])
            .arg(&file)
            .status()?;
    } else {
        print!("{}", std::fs::read_to_string(&file)?);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_z_flag() {
        let v = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
        assert_eq!(take_flag(v("-Syuz")), v("-Syu"));
        assert_eq!(take_flag(v("-Sz foo")), v("-S foo"));
        assert_eq!(take_flag(v("install -z foo")), v("install foo"));
        assert_eq!(take_flag(v("upgrade --zenity")), v("upgrade"));
        assert_eq!(take_flag(v("-S -- -zfoo")), v("-S -- -zfoo"));
        assert_eq!(take_flag(v("-Syu")), v("-Syu"));
    }

    #[test]
    fn strips_colors() {
        assert_eq!(plain("\x1b[1;31merror:\x1b[0m x\r"), "error: x");
        assert_eq!(plain("\x1b[2K\x1b[1Gdone"), "done");
    }

    #[test]
    fn unquotes_saved_values() {
        assert_eq!(unquote("':0'"), ":0");
        assert_eq!(unquote(r"'it'\''s'"), "it's");
    }
}
