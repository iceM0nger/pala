//! Update notifier, so updates are not missed:
//!   `pala check [--notify]`  looks for updates as the user (no root), saves
//!                           the result, and sends a desktop notification that
//!                           stays until closed, again every `remind_hours`.
//!   `pala notice`           one line for the shell prompt, from the saved
//!                           result (instant, no network).
//!   `pala notifier enable`  a systemd user timer running `pala check --notify`.
use crate::exec::which;
use anyhow::{Context, Result, bail};
use console::style;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;

const UNIT: &str = "pala-check";

#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// Unix time of the check.
    pub checked: i64,
    pub repo: Vec<String>,
    pub aur: Vec<String>,
    pub flatpak: Vec<String>,
    pub news: usize,
    /// When the last notification went out, and for which updates.
    pub notified: i64,
    pub notified_key: String,
}

impl State {
    pub fn total(&self) -> usize {
        self.repo.len() + self.aur.len() + self.flatpak.len()
    }
    fn key(&self) -> String {
        format!(
            "{}|{}|{}|{}",
            self.repo.join(","),
            self.aur.join(","),
            self.flatpak.join(","),
            self.news
        )
    }
}

fn is_root() -> bool {
    // SAFETY: geteuid has no preconditions.
    unsafe { libc::geteuid() == 0 }
}

fn state_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("PALA_STATE") {
        return Some(p.into());
    }
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    Some(base.join("pala/updates.json"))
}

fn load() -> State {
    state_path()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|d| serde_json::from_slice(&d).ok())
        .unwrap_or_default()
}

fn save(s: &State) -> Result<()> {
    let p = state_path().context("no HOME to keep the update state in")?;
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&p, serde_json::to_vec_pretty(s)?)?;
    Ok(())
}

/// Notify when something is waiting and it is new, or the last reminder
/// is `remind_hours` old.
pub fn should_notify(s: &State, prev: &State, now: i64, remind_hours: u64) -> bool {
    if s.total() == 0 && s.news == 0 {
        return false;
    }
    s.key() != prev.notified_key || now - prev.notified >= (remind_hours * 3600) as i64
}

/// The shell line, or None when nothing waits or the result is outdated
/// (packages changed after the check, e.g. the upgrade was done).
pub fn notice_line(s: &State, local_db_changed: Option<i64>) -> Option<String> {
    if s.checked == 0 || local_db_changed.is_some_and(|t| t > s.checked) {
        return None;
    }
    let mut parts = Vec::new();
    if s.total() > 0 {
        let mut extra = Vec::new();
        if !s.aur.is_empty() {
            extra.push(format!("{} AUR", s.aur.len()));
        }
        if !s.flatpak.is_empty() {
            extra.push(format!("{} Flatpak", s.flatpak.len()));
        }
        let aur = if extra.is_empty() {
            String::new()
        } else {
            format!(" ({})", extra.join(", "))
        };
        parts.push(format!(
            "{} update{} waiting{aur}",
            s.total(),
            if s.total() == 1 { "" } else { "s" }
        ));
    }
    if s.news > 0 {
        parts.push(format!("{} Arch News", s.news));
    }
    if parts.is_empty() {
        return None;
    }
    parts.push("run pala -Syu".into());
    Some(parts.join(" · "))
}

fn repo_updates() -> Result<Vec<String>> {
    Ok(repo_updates_raw()?
        .into_iter()
        .map(|(n, o, v)| format!("{n} {o} -> {v}"))
        .collect())
}

/// Repo updates from a fresh private copy of the databases
/// (`checkupdates`, no root needed): (name, old, new).
pub fn repo_updates_raw() -> Result<Vec<(String, String, String)>> {
    if !which("checkupdates") {
        bail!("install pacman-contrib for repo update checks (checkupdates)");
    }
    let out = Command::new("checkupdates")
        .env("LC_ALL", "C")
        .output()
        .context("failed to run checkupdates")?;
    match out.status.code() {
        Some(0) | Some(2) => {}
        _ => bail!(
            "checkupdates failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ),
    }
    Ok(crate::aur::parse_updates(&String::from_utf8_lossy(
        &out.stdout,
    )))
}

pub fn check(notify: bool) -> Result<()> {
    if is_root() {
        bail!("run `pala check` as your user, not as root");
    }
    let prev = load();
    let mut s = State {
        checked: chrono::Utc::now().timestamp(),
        notified: prev.notified,
        notified_key: prev.notified_key.clone(),
        ..State::default()
    };
    match repo_updates() {
        Ok(r) => s.repo = r,
        Err(e) => crate::ui::warn(format!("{e:#}")),
    }
    if crate::aur::enabled() {
        match crate::aur::updates(&[]) {
            Ok(l) => {
                s.aur = l
                    .into_iter()
                    .map(|(n, o, v)| format!("{n} {o} -> {v}"))
                    .collect()
            }
            Err(e) => crate::ui::warn(format!("AUR check failed: {e:#}")),
        }
    }
    if crate::flatpak::enabled() {
        match crate::flatpak::updates() {
            Ok(c) => {
                s.flatpak = c
                    .into_iter()
                    .map(|c| {
                        format!(
                            "{} {} -> {}",
                            c.name,
                            c.old_version
                                .filter(|v| !v.is_empty())
                                .unwrap_or("?".into()),
                            c.new_version.unwrap_or_default()
                        )
                    })
                    .collect()
            }
            Err(e) => crate::ui::warn(format!("Flatpak check failed: {e:#}")),
        }
    }
    if crate::settings::settings().news
        && let Ok(items) = crate::news::fetch()
    {
        s.news = crate::news::unseen(&items, crate::news::last_seen(), chrono::Utc::now()).len();
    }

    let blue = || style("::").blue().bold();
    if s.total() == 0 && s.news == 0 {
        println!("{} System is up to date.", blue());
    } else {
        for (title, list) in [
            ("Repo updates", &s.repo),
            ("AUR updates", &s.aur),
            ("Flatpak updates", &s.flatpak),
        ] {
            if !list.is_empty() {
                println!("{} {}", blue(), style(title).bold());
                for l in list {
                    println!("   {l}");
                }
            }
        }
        if s.news > 0 {
            println!("{} {} unread Arch News", blue(), s.news);
        }
    }

    let remind = crate::settings::settings().remind_hours;
    if notify && should_notify(&s, &prev, s.checked, remind) {
        send_notification(&s);
        s.notified = s.checked;
        s.notified_key = s.key();
    }
    save(&s)
}

fn notification_text(s: &State) -> (String, String) {
    let title = match s.total() {
        0 => "Arch News to read".to_string(),
        1 => "1 update available".to_string(),
        n => format!("{n} updates available"),
    };
    let mut body = Vec::new();
    if !s.repo.is_empty() {
        body.push(format!("{} from the repos", s.repo.len()));
    }
    if !s.aur.is_empty() {
        body.push(format!("{} from the AUR", s.aur.len()));
    }
    if !s.flatpak.is_empty() {
        body.push(format!("{} Flatpak", s.flatpak.len()));
    }
    if s.news > 0 {
        body.push(format!("{} Arch News", s.news));
    }
    (
        title,
        format!("{}\nClick to run pala -Syu", body.join(" · ")),
    )
}

/// Show the notification through `pala notify-popup`, which waits for the
/// click. It runs in its own systemd unit, so the hourly check can finish.
fn send_notification(s: &State) {
    if !which("notify-send") {
        return;
    }
    let (title, body) = notification_text(s);
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    if which("systemd-run") {
        // A fixed unit name: a new reminder takes over from the old one.
        let _ = Command::new("systemctl")
            .args(["--user", "stop", "pala-notify.service"])
            .stderr(std::process::Stdio::null())
            .status();
        let ok = Command::new("systemd-run")
            .args(["--user", "--collect", "--quiet", "--unit=pala-notify", "--"])
            .arg(&exe)
            .args(["notify-popup", &title, &body])
            .status()
            .is_ok_and(|st| st.success());
        if ok {
            return;
        }
    }
    // No systemd user session: a detached process.
    use std::os::unix::process::CommandExt;
    let _ = unsafe {
        Command::new(&exe)
            .args(["notify-popup", &title, &body])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .pre_exec(|| {
                libc::setsid();
                Ok(())
            })
            .spawn()
    };
}

fn popup_id_path() -> Option<PathBuf> {
    state_path().map(|p| p.with_file_name("notification-id"))
}

/// Show the notification and wait: a click (or "Update now") opens a
/// terminal running `pala -Syu`. Replaces pala's previous notification.
pub fn popup(title: &str, body: &str) -> Result<()> {
    let id_file = popup_id_path();
    let old_id = id_file
        .as_ref()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| s.parse::<u32>().is_ok());
    let mut cmd = Command::new("notify-send");
    // critical: stays on screen until closed, and in the history after.
    cmd.args([
        "-u",
        "critical",
        "-a",
        "pala",
        "-i",
        "system-software-update",
    ])
    .args(["-p", "-A", "default=Update now", "-A", "update=Update now"]);
    if let Some(id) = &old_id {
        cmd.args(["-r", id]);
    }
    let mut child = cmd
        .arg(title)
        .arg(body)
        .stdout(std::process::Stdio::piped())
        .spawn()
        .context("failed to run notify-send")?;
    let out = child.stdout.take().context("no output from notify-send")?;
    let mut lines = std::io::BufRead::lines(std::io::BufReader::new(out));
    // First line: the notification id (-p), then the action, if clicked.
    if let (Some(Ok(id)), Some(p)) = (lines.next(), &id_file) {
        let _ = std::fs::write(p, id.trim());
    }
    let action = lines.next().and_then(|l| l.ok()).unwrap_or_default();
    let _ = child.wait();
    // stderr goes to the journal: journalctl --user -u pala-notify
    if matches!(action.trim(), "default" | "update") {
        eprintln!("pala: notification clicked");
        open_terminal()?;
    } else {
        eprintln!("pala: notification closed");
    }
    Ok(())
}

/// Terminals tried in order when `terminal = auto`, with how each one is
/// told to run a command.
const TERMINALS: &[(&str, &[&str])] = &[
    ("konsole", &["-e"]),
    ("ghostty", &["-e"]),
    ("kitty", &[]),
    ("alacritty", &["-e"]),
    ("wezterm", &["start", "--"]),
    ("foot", &[]),
    ("gnome-terminal", &["--"]),
    ("kgx", &["--"]),
    ("xfce4-terminal", &["-x"]),
    ("tilix", &["-e"]),
    ("xterm", &["-e"]),
];

/// The command line that opens a terminal running `script`.
pub fn terminal_command(
    setting: &str,
    script: &str,
    found: impl Fn(&str) -> bool,
) -> Option<Vec<String>> {
    let run = ["sh".to_string(), "-c".to_string(), script.to_string()];
    if setting != "auto" {
        // "foot", "kitty", or a full prefix like "wezterm start --".
        let mut words: Vec<String> = setting.split_whitespace().map(str::to_string).collect();
        if words.len() == 1
            && let Some((_, flags)) = TERMINALS.iter().find(|(t, _)| *t == words[0])
        {
            words.extend(flags.iter().map(|f| f.to_string()));
        }
        words.extend(run);
        return Some(words);
    }
    TERMINALS.iter().find(|(t, _)| found(t)).map(|(t, flags)| {
        let mut v = vec![t.to_string()];
        v.extend(flags.iter().map(|f| f.to_string()));
        v.extend(run.clone());
        v
    })
}

fn open_terminal() -> Result<()> {
    let setting = crate::settings::settings().terminal.clone();
    let script = "pala -Syu; echo; printf 'Press Enter to close '; read _";
    let argv = std::env::var("TERMINAL")
        .ok()
        .filter(|_| setting == "auto")
        .and_then(|t| terminal_command(&t, script, which))
        .filter(|v| which(&v[0]))
        .or_else(|| terminal_command(&setting, script, which))
        .context("no terminal found: set `terminal` in pala.conf [options]")?;
    eprintln!("pala: opening {}", argv.join(" "));
    // In a unit of its own: when this helper's unit ends, systemd stops
    // every process in it, and would close the new terminal right away.
    if which("systemd-run") {
        let st = Command::new("systemd-run")
            .args(["--user", "--collect", "--quiet", "--"])
            .args(&argv)
            .status();
        if st.is_ok_and(|s| s.success()) {
            return Ok(());
        }
        eprintln!("pala: systemd-run failed, starting the terminal directly");
    }
    Command::new(&argv[0])
        .args(&argv[1..])
        .spawn()
        .with_context(|| format!("failed to start {}", argv[0]))?;
    Ok(())
}

/// For the shell: `pala notice` in ~/.zshrc.
pub fn notice() -> Result<()> {
    let local = Path::new("/var/lib/pacman/local");
    let changed = std::fs::metadata(local)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64);
    if let Some(line) = notice_line(&load(), changed) {
        println!("{} {}", style("::").blue().bold(), style(line).bold());
    }
    Ok(())
}

fn unit_dir() -> Result<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .context("no HOME")?;
    Ok(base.join("systemd/user"))
}

pub fn service_file(exe: &str) -> String {
    format!(
        "[Unit]\nDescription=Check for updates (pala)\nWants=network-online.target\nAfter=network-online.target\n\n\
         [Service]\nType=oneshot\nExecStart={exe} check --notify\n"
    )
}

pub const TIMER_FILE: &str = "[Unit]\nDescription=Check for updates every hour (pala)\n\n\
     [Timer]\nOnBootSec=3min\nOnUnitActiveSec=1h\nRandomizedDelaySec=2min\n\n\
     [Install]\nWantedBy=timers.target\n";

fn systemctl(args: &[&str]) -> Result<()> {
    let st = Command::new("systemctl")
        .arg("--user")
        .args(args)
        .status()
        .context("failed to run systemctl")?;
    if !st.success() {
        bail!("systemctl --user {} failed", args.join(" "));
    }
    Ok(())
}

pub fn enable() -> Result<()> {
    if is_root() {
        bail!("run `pala notifier enable` as your user, without sudo");
    }
    // Undo an earlier `disable` on a system that turns the timer on itself.
    let _ = quiet_systemctl(&["unmask", &format!("{UNIT}.timer")]);
    let dirs = system_dirs();
    if packaged_unit(&dirs).is_none() {
        // No units from the package: write our own copies.
        let exe = std::env::current_exe().context("cannot find the pala binary")?;
        let dir = unit_dir()?;
        std::fs::create_dir_all(&dir)?;
        std::fs::write(
            dir.join(format!("{UNIT}.service")),
            service_file(&exe.to_string_lossy()),
        )?;
        std::fs::write(dir.join(format!("{UNIT}.timer")), TIMER_FILE)?;
    }
    systemctl(&["daemon-reload"])?;
    systemctl(&["enable", "--now", &format!("{UNIT}.timer")])?;
    let blue = style("::").blue().bold();
    println!("{blue} Update checks every hour, first one in about 3 minutes.");
    println!("{blue} Notifications stay until you close them, and come back every few hours");
    println!("   while updates wait (remind_hours in pala.conf).");
    println!("{blue} So every new terminal reminds you too, add this to ~/.zshrc:");
    println!(
        "   {}",
        style("command -v pala >/dev/null && pala notice").bold()
    );
    println!(
        "   {}",
        style("(with Powerlevel10k: at the very top, above the instant-prompt block)").dim()
    );
    Ok(())
}

pub fn disable() -> Result<()> {
    if is_root() {
        bail!("run `pala notifier disable` as your user, without sudo");
    }
    let timer = format!("{UNIT}.timer");
    let _ = quiet_systemctl(&["disable", "--now", &timer]);
    let dir = unit_dir()?;
    for ext in ["service", "timer"] {
        let _ = std::fs::remove_file(dir.join(format!("{UNIT}.{ext}")));
    }
    let _ = systemctl(&["daemon-reload"]);
    let blue = style("::").blue().bold();
    if system_enabled(&system_dirs()) {
        // `disable` cannot remove a link the package put in
        // /usr/lib/systemd/user: only a mask stops the timer.
        systemctl(&["mask", "--now", &timer])
            .context("could not turn off the timer the system enables")?;
        println!("{blue} Update notifier turned off for your account.");
        println!(
            "   {}",
            style(
                "This system turns it on for every account; `pala notifier enable` brings it back."
            )
            .dim()
        );
    } else {
        println!("{blue} Update notifier turned off.");
    }
    Ok(())
}

/// Where packages and the admin put user units, admin first.
fn system_dirs() -> Vec<PathBuf> {
    match std::env::var_os("PALA_SYSTEMD_USER_DIRS") {
        Some(v) => std::env::split_paths(&v).collect(),
        None => vec![
            PathBuf::from("/etc/systemd/user"),
            PathBuf::from("/usr/lib/systemd/user"),
        ],
    }
}

/// The timer unit a package installed, if any.
fn packaged_unit(dirs: &[PathBuf]) -> Option<PathBuf> {
    dirs.iter()
        .map(|d| d.join(format!("{UNIT}.timer")))
        .find(|p| p.exists())
}

/// True when the system turns the timer on for every account: a wants-link
/// next to the unit, which `systemctl --user disable` cannot remove.
fn system_enabled(dirs: &[PathBuf]) -> bool {
    dirs.iter().any(|d| {
        d.join(format!("timers.target.wants/{UNIT}.timer"))
            .symlink_metadata()
            .is_ok()
    })
}

fn quiet_systemctl(args: &[&str]) -> Result<()> {
    let st = Command::new("systemctl")
        .arg("--user")
        .args(args)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .context("failed to run systemctl")?;
    if !st.success() {
        bail!("systemctl --user {} failed", args.join(" "));
    }
    Ok(())
}

/// What `systemctl --user is-enabled` says about the timer.
fn timer_state() -> String {
    Command::new("systemctl")
        .args(["--user", "is-enabled", &format!("{UNIT}.timer")])
        .stderr(std::process::Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

/// One status line from the unit state and whether the system enables it.
fn state_line(state: &str, by_system: bool) -> String {
    match state {
        "masked" | "masked-runtime" => "turned off for your account (pala notifier enable)".into(),
        _ if by_system => "on, enabled by the system for every account".into(),
        "enabled" | "enabled-runtime" | "static" | "alias" | "indirect" | "generated" => {
            "on".into()
        }
        _ => "off (pala notifier enable)".into(),
    }
}

pub fn status() -> Result<()> {
    println!(
        "{} Update notifier: {}",
        style("::").blue().bold(),
        style(state_line(&timer_state(), system_enabled(&system_dirs()))).bold()
    );
    let _ = Command::new("systemctl")
        .args([
            "--user",
            "list-timers",
            &format!("{UNIT}.timer"),
            "--no-pager",
        ])
        .status();
    let s = load();
    if s.checked > 0 {
        let when = chrono::DateTime::from_timestamp(s.checked, 0)
            .map(|d| {
                d.with_timezone(&chrono::Local)
                    .format("%Y-%m-%d %H:%M")
                    .to_string()
            })
            .unwrap_or_default();
        println!(
            "{} last check {when}: {} repo, {} AUR, {} Arch News",
            style("::").blue().bold(),
            s.repo.len(),
            s.aur.len(),
            s.news
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(repo: usize, aur: usize, news: usize) -> State {
        State {
            checked: 1000,
            repo: (0..repo).map(|i| format!("r{i} 1 -> 2")).collect(),
            aur: (0..aur).map(|i| format!("a{i} 1 -> 2")).collect(),
            news,
            ..State::default()
        }
    }

    #[test]
    fn notifies_new_updates_and_reminds() {
        let now = 100_000;
        let s = st(2, 1, 0);
        // nothing notified yet
        assert!(should_notify(&s, &State::default(), now, 3));
        // same updates, notified an hour ago: quiet
        let prev = State {
            notified: now - 3600,
            notified_key: s.key(),
            ..State::default()
        };
        assert!(!should_notify(&s, &prev, now, 3));
        // ... three hours ago: remind
        let prev = State {
            notified: now - 3 * 3600,
            ..prev
        };
        assert!(should_notify(&s, &prev, now, 3));
        // a new update arrives: notify at once
        let prev = State {
            notified: now - 60,
            notified_key: s.key(),
            ..State::default()
        };
        assert!(should_notify(&st(3, 1, 0), &prev, now, 3));
        assert!(!should_notify(&st(0, 0, 0), &State::default(), now, 3));
    }

    #[test]
    fn terminal_command_lines() {
        let none = |_: &str| false;
        let only = |name: &'static str| move |t: &str| t == name;
        assert_eq!(terminal_command("auto", "x", none), None);
        assert_eq!(
            terminal_command("auto", "x", only("kitty")).unwrap(),
            vec!["kitty", "sh", "-c", "x"]
        );
        assert_eq!(
            terminal_command("auto", "x", only("konsole")).unwrap(),
            vec!["konsole", "-e", "sh", "-c", "x"]
        );
        assert_eq!(
            terminal_command("wezterm", "x", none).unwrap(),
            vec!["wezterm", "start", "--", "sh", "-c", "x"]
        );
        assert_eq!(
            terminal_command("myterm --run", "x", none).unwrap(),
            vec!["myterm", "--run", "sh", "-c", "x"]
        );
    }

    #[test]
    fn finds_units_the_system_enables() {
        let tmp = std::env::temp_dir().join(format!("pala-units-{}", std::process::id()));
        let (etc, usr) = (tmp.join("etc"), tmp.join("usr"));
        std::fs::create_dir_all(usr.join("timers.target.wants")).unwrap();
        std::fs::create_dir_all(&etc).unwrap();
        let dirs = vec![etc.clone(), usr.clone()];
        assert_eq!(packaged_unit(&dirs), None);
        assert!(!system_enabled(&dirs));
        std::fs::write(usr.join("pala-check.timer"), TIMER_FILE).unwrap();
        assert_eq!(packaged_unit(&dirs), Some(usr.join("pala-check.timer")));
        assert!(!system_enabled(&dirs));
        std::os::unix::fs::symlink(
            "../pala-check.timer",
            usr.join("timers.target.wants/pala-check.timer"),
        )
        .unwrap();
        assert!(system_enabled(&dirs));
        std::fs::remove_dir_all(&tmp).unwrap();

        assert!(state_line("enabled", true).contains("by the system"));
        assert!(state_line("masked", true).starts_with("turned off"));
        assert_eq!(state_line("enabled", false), "on");
        assert!(state_line("disabled", false).starts_with("off"));
    }

    #[test]
    fn packaged_units_match_the_written_ones() {
        let root = env!("CARGO_MANIFEST_DIR");
        let svc = std::fs::read_to_string(format!("{root}/packaging/systemd/pala-check.service"))
            .unwrap();
        let timer =
            std::fs::read_to_string(format!("{root}/packaging/systemd/pala-check.timer")).unwrap();
        assert_eq!(svc, service_file("/usr/bin/pala"));
        assert_eq!(timer, TIMER_FILE);
    }

    #[test]
    fn notice_lines() {
        assert_eq!(
            notice_line(&st(3, 1, 1), Some(900)).as_deref(),
            Some("4 updates waiting (1 AUR) · 1 Arch News · run pala -Syu")
        );
        assert_eq!(
            notice_line(&st(1, 0, 0), None).as_deref(),
            Some("1 update waiting · run pala -Syu")
        );
        // upgraded after the check: stale, say nothing
        assert_eq!(notice_line(&st(3, 0, 0), Some(2000)), None);
        assert_eq!(notice_line(&st(0, 0, 0), None), None);
        assert_eq!(notice_line(&State::default(), None), None);
    }
}
