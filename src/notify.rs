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
pub struct State {
    /// Unix time of the check.
    pub checked: i64,
    pub repo: Vec<String>,
    pub aur: Vec<String>,
    pub news: usize,
    /// When the last notification went out, and for which updates.
    pub notified: i64,
    pub notified_key: String,
}

impl State {
    pub fn total(&self) -> usize {
        self.repo.len() + self.aur.len()
    }
    fn key(&self) -> String {
        format!(
            "{}|{}|{}",
            self.repo.join(","),
            self.aur.join(","),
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
        let aur = if s.aur.is_empty() {
            String::new()
        } else {
            format!(" ({} AUR)", s.aur.len())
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
    Ok(lines(&String::from_utf8_lossy(&out.stdout)))
}

fn lines(text: &str) -> Vec<String> {
    crate::aur::parse_updates(text)
        .into_iter()
        .map(|(n, o, v)| format!("{n} {o} -> {v}"))
        .collect()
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
    if let Some(h) = crate::aur::helper() {
        match crate::aur::update_lines(&h) {
            Ok(l) => {
                s.aur = l
                    .into_iter()
                    .map(|(n, o, v)| format!("{n} {o} -> {v}"))
                    .collect()
            }
            Err(e) => crate::ui::warn(format!("AUR check failed: {e:#}")),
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
        for (title, list) in [("Repo updates", &s.repo), ("AUR updates", &s.aur)] {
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

fn send_notification(s: &State) {
    if !which("notify-send") {
        return;
    }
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
    if s.news > 0 {
        body.push(format!("{} Arch News", s.news));
    }
    let body = format!("{}\nRun: pala -Syu", body.join(" · "));
    // critical: stays on screen until closed, and in the history after.
    let _ = Command::new("notify-send")
        .args([
            "-u",
            "critical",
            "-a",
            "pala",
            "-i",
            "system-software-update",
        ])
        .arg(&title)
        .arg(&body)
        .status();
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
    let exe = std::env::current_exe().context("cannot find the pala binary")?;
    let dir = unit_dir()?;
    std::fs::create_dir_all(&dir)?;
    std::fs::write(
        dir.join(format!("{UNIT}.service")),
        service_file(&exe.to_string_lossy()),
    )?;
    std::fs::write(dir.join(format!("{UNIT}.timer")), TIMER_FILE)?;
    systemctl(&["daemon-reload"])?;
    systemctl(&["enable", "--now", &format!("{UNIT}.timer")])?;
    let blue = style("::").blue().bold();
    println!("{blue} Update checks every hour, first one in about 3 minutes.");
    println!("{blue} Notifications stay until you close them, and come back every few hours");
    println!("   while updates wait (remind_hours in pala.conf).");
    println!("{blue} So every new terminal reminds you too, add this line to ~/.zshrc:");
    println!(
        "   {}",
        style("command -v pala >/dev/null && pala notice").bold()
    );
    Ok(())
}

pub fn disable() -> Result<()> {
    if is_root() {
        bail!("run `pala notifier disable` as your user, without sudo");
    }
    let _ = systemctl(&["disable", "--now", &format!("{UNIT}.timer")]);
    let dir = unit_dir()?;
    for ext in ["service", "timer"] {
        let _ = std::fs::remove_file(dir.join(format!("{UNIT}.{ext}")));
    }
    let _ = systemctl(&["daemon-reload"]);
    println!("{} Update notifier turned off.", style("::").blue().bold());
    Ok(())
}

pub fn status() -> Result<()> {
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
