//! After an upgrade: config files to merge (.pacnew / .pacsave), services
//! still running replaced code, and whether the running kernel is gone.
use console::style;
use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

/// `*.pacnew` / `*.pacsave` files under `root` (normally /etc).
pub fn pacnew_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            let p = e.path();
            if ft.is_dir() {
                stack.push(p);
            } else if p
                .extension()
                .is_some_and(|x| x == "pacnew" || x == "pacsave")
            {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// A process map that still uses a file from /usr that this transaction
/// replaced (`replaced`: the files of the packages it installed). A deleted
/// file no package of this run owns (an earlier update, a live system's
/// overlay) is not this update's doing, so it is left out.
pub fn uses_deleted(maps: &str, replaced: &HashSet<String>) -> bool {
    maps.lines().any(|l| {
        let Some(path) = l.strip_suffix(" (deleted)") else {
            return false;
        };
        // the path: everything after the 5th field (it may contain spaces)
        let path = path
            .split_whitespace()
            .skip(5)
            .collect::<Vec<_>>()
            .join(" ");
        path.starts_with("/usr/") && replaced.contains(&path)
    })
}

/// Files owned by these packages (`pacman -Qlq`), as /proc/<pid>/maps names
/// them.
pub fn package_files(names: &[String]) -> HashSet<String> {
    if names.is_empty() {
        return HashSet::new();
    }
    let out = crate::pacman::command()
        .arg("-Qlq")
        .args(names)
        .env("LC_ALL", "C")
        .stderr(std::process::Stdio::null())
        .output();
    out.map(|o| {
        String::from_utf8_lossy(&o.stdout)
            .lines()
            .filter(|l| l.starts_with("/usr/") && !l.ends_with('/'))
            .map(String::from)
            .collect()
    })
    .unwrap_or_default()
}

/// The systemd unit of a process from /proc/<pid>/cgroup: a system service,
/// or None for user sessions, scopes and the like.
pub fn system_unit(cgroup: &str) -> Option<String> {
    let path = cgroup.lines().find_map(|l| l.strip_prefix("0::"))?;
    let rest = path.strip_prefix("/system.slice/")?;
    rest.split('/')
        .find(|seg| seg.ends_with(".service"))
        .map(str::to_string)
}

/// (system services, number of other processes) still running replaced code.
pub fn stale_processes(proc_root: &Path, replaced: &HashSet<String>) -> (BTreeSet<String>, usize) {
    let me = std::process::id().to_string();
    let mut units = BTreeSet::new();
    let mut others = 0;
    let Ok(rd) = std::fs::read_dir(proc_root) else {
        return (units, 0);
    };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if !name.bytes().all(|b| b.is_ascii_digit()) || name == me {
            continue;
        }
        let Ok(maps) = std::fs::read_to_string(e.path().join("maps")) else {
            continue;
        };
        if !uses_deleted(&maps, replaced) {
            continue;
        }
        match std::fs::read_to_string(e.path().join("cgroup"))
            .ok()
            .and_then(|c| system_unit(&c))
        {
            Some(u) => {
                units.insert(u);
            }
            None => others += 1,
        }
    }
    (units, others)
}

/// The running kernel's modules are gone: it was upgraded or removed.
pub fn kernel_replaced() -> Option<String> {
    // SAFETY: uname fills the struct we pass; zeroed is a valid start.
    let mut u: libc::utsname = unsafe { std::mem::zeroed() };
    if unsafe { libc::uname(&mut u) } != 0 {
        return None;
    }
    let release = unsafe { std::ffi::CStr::from_ptr(u.release.as_ptr()) }
        .to_string_lossy()
        .to_string();
    let modules = Path::new("/usr/lib/modules");
    // No modules at all (container, unusual setup): nothing to judge by.
    let any = std::fs::read_dir(modules).is_ok_and(|mut d| d.next().is_some());
    (any && !modules.join(&release).exists()).then_some(release)
}

fn editor() -> &'static str {
    if crate::exec::which("nvim") {
        "nvim"
    } else {
        "vim"
    }
}

/// pacdiff's DIFFPROG: it passes (new file, current file); open them the
/// other way round, so your file is on the left and the new one on the right.
pub fn diffprog(files: &[String]) -> anyhow::Result<()> {
    use std::os::unix::process::CommandExt;
    let mut args: Vec<&String> = files.iter().collect();
    if args.len() == 2 {
        args.swap(0, 1);
    }
    let err = std::process::Command::new(editor())
        .arg("-d")
        .args(args)
        .exec();
    Err(err.into())
}

/// A `.pacnew` with the same content as the file in use brings nothing new.
pub fn identical_pacnew(pacnew: &Path) -> bool {
    if pacnew.extension().is_none_or(|x| x != "pacnew") {
        return false;
    }
    let live = pacnew.with_extension("");
    match (std::fs::read(pacnew), std::fs::read(&live)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Services pala never restarts by itself: restarting them ends the desktop
/// session or logins (display managers, dbus, logind, gettys).
pub fn unsafe_to_restart(unit: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "sddm",
        "gdm",
        "lightdm",
        "ly.",
        "greetd",
        "plasmalogin",
        "display-manager",
        "dbus",
        "systemd-logind",
        "getty@",
        "serial-getty@",
        "user@",
    ];
    PREFIXES.iter().any(|p| unit.starts_with(p))
}

fn is_root() -> bool {
    // SAFETY: geteuid has no preconditions.
    unsafe { libc::geteuid() == 0 }
}

/// After an upgrade. `interactive`: a person is at the terminal, so pala may
/// offer to merge config files and restart services (never with --noconfirm).
/// `changed`: the packages this run installed or upgraded.
pub fn report(interactive: bool, changed: &[String]) {
    if !crate::settings::settings().after_upgrade {
        return;
    }
    let ask = interactive && is_root();
    let blue = || style("::").blue().bold();

    // Config files: back up first, then drop identical .pacnew files,
    // then the red help box and the offer to merge.
    let mut files = pacnew_files(Path::new("/etc"));
    let mut backup: Option<PathBuf> = None;
    if is_root() && !files.is_empty() {
        match crate::merge::backup(&files) {
            Ok(b) => backup = Some(b),
            Err(e) => crate::ui::warn(format!("config backup failed: {e:#}")),
        }
    }
    if backup.is_some() {
        let (same, rest): (Vec<PathBuf>, Vec<PathBuf>) =
            files.into_iter().partition(|f| identical_pacnew(f));
        let removed = same
            .iter()
            .filter(|f| std::fs::remove_file(f).is_ok())
            .count();
        if removed > 0 {
            println!(
                "\n{} {}",
                blue(),
                style(format!(
                    "Removed {removed} .pacnew file{} identical to the file in use",
                    if removed == 1 { "" } else { "s" }
                ))
                .dim()
            );
        }
        files = rest;
    }
    if !files.is_empty() {
        println!(
            "\n{} {} {}",
            blue(),
            style("Config files to merge").bold(),
            style(format!("({})", files.len())).dim()
        );
        crate::merge::print_box(&crate::merge::help_box(backup.as_deref(), &files));
        // pacdiff passes (new, current); `pala diffprog` shows yours on the left.
        let exe = std::env::current_exe()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_else(|_| "pala".into());
        let diffprog = format!("{exe} diffprog");
        if crate::exec::which("pacdiff") {
            // Never merge without a backup.
            if ask
                && backup.is_some()
                && crate::ui::confirm(&format!(
                    "Merge them now with pacdiff ({}: yours left, new right)?",
                    editor()
                ))
                .unwrap_or(false)
            {
                let _ = std::process::Command::new("pacdiff")
                    .env("DIFFPROG", &diffprog)
                    .status();
                if let Some(b) = &backup {
                    println!(
                        "{} {} {}",
                        blue(),
                        style("Something wrong? Restore everything:").bold(),
                        style(format!("sudo tar -xzf {} -C /", b.display())).bold()
                    );
                }
            } else {
                println!(
                    "   {}",
                    style("merge them later with: sudo DIFFPROG=\"pala diffprog\" pacdiff").dim()
                );
            }
        }
    }

    // Services and other processes still running replaced code.
    let replaced = package_files(changed);
    let (units, others) = if replaced.is_empty() {
        (BTreeSet::new(), 0)
    } else {
        stale_processes(Path::new("/proc"), &replaced)
    };
    if !units.is_empty() || others > 0 {
        println!(
            "\n{} {} {}",
            blue(),
            style("Still running old code").bold(),
            style("(restart to use the update)").dim()
        );
        let (risky, safe): (Vec<&String>, Vec<&String>) =
            units.iter().partition(|u| unsafe_to_restart(u));
        for u in &safe {
            println!("   {u}");
        }
        for u in &risky {
            println!(
                "   {u} {}",
                style("(ends your session: log out or reboot)").dim()
            );
        }
        if !safe.is_empty() {
            let list: Vec<&str> = safe.iter().map(|s| s.as_str()).collect();
            if ask
                && crate::ui::confirm(&format!(
                    "Restart {} service{} now?",
                    list.len(),
                    if list.len() == 1 { "" } else { "s" }
                ))
                .unwrap_or(false)
            {
                let st = std::process::Command::new("systemctl")
                    .arg("restart")
                    .args(&list)
                    .status();
                match st {
                    Ok(s) if s.success() => println!("{} Restarted.", blue()),
                    _ => crate::ui::warn("some services failed to restart: see systemctl --failed"),
                }
            } else {
                println!(
                    "   {}",
                    style(format!("sudo systemctl restart {}", list.join(" "))).dim()
                );
            }
        }
        if others > 0 {
            println!(
                "   {}",
                style(format!(
                    "{others} other process{} (apps, your session): restart them or log out and in",
                    if others == 1 { "" } else { "es" }
                ))
                .dim()
            );
        }
    }
    if let Some(k) = kernel_replaced() {
        println!(
            "\n{} {} {}",
            style("::").yellow().bold(),
            style("Reboot needed").yellow().bold(),
            style(format!("(the running kernel {k} was replaced)")).dim()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spots_identical_pacnew() {
        let root = std::env::temp_dir().join(format!("pala-same-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("a.conf"), "x=1\n").unwrap();
        std::fs::write(root.join("a.conf.pacnew"), "x=1\n").unwrap();
        std::fs::write(root.join("b.conf"), "x=1\n").unwrap();
        std::fs::write(root.join("b.conf.pacnew"), "x=2\n").unwrap();
        std::fs::write(root.join("c.conf.pacsave"), "x=1\n").unwrap();
        let same = identical_pacnew(&root.join("a.conf.pacnew"));
        let diff = identical_pacnew(&root.join("b.conf.pacnew"));
        let save = identical_pacnew(&root.join("c.conf.pacsave"));
        let _ = std::fs::remove_dir_all(&root);
        assert!(same);
        assert!(!diff);
        assert!(!save);
    }

    #[test]
    fn never_restarts_session_services() {
        for u in [
            "sddm.service",
            "gdm.service",
            "dbus-broker.service",
            "systemd-logind.service",
            "getty@tty1.service",
            "user@1000.service",
        ] {
            assert!(unsafe_to_restart(u), "{u}");
        }
        for u in [
            "NetworkManager.service",
            "cups.service",
            "polkit.service",
            "udisks2.service",
        ] {
            assert!(!unsafe_to_restart(u), "{u}");
        }
    }

    #[test]
    fn finds_pacnew_files() {
        let root = std::env::temp_dir().join(format!("pala-etc-{}", std::process::id()));
        std::fs::create_dir_all(root.join("pacman.d")).unwrap();
        std::fs::write(root.join("pacman.conf.pacnew"), "").unwrap();
        std::fs::write(root.join("pacman.d/mirrorlist.pacsave"), "").unwrap();
        std::fs::write(root.join("fstab"), "").unwrap();
        let found = pacnew_files(&root);
        let _ = std::fs::remove_dir_all(&root);
        assert_eq!(found.len(), 2, "{found:?}");
    }

    #[test]
    fn detects_replaced_libraries() {
        let replaced: HashSet<String> = [
            "/usr/lib/libssl.so.3",
            "/usr/lib/qt6/plugins/kwin/effects/better blur.so",
        ]
        .map(String::from)
        .into();
        let maps = "7f00-7f10 r-xp 00000000 103:02 123 /usr/lib/libssl.so.3 (deleted)\n";
        assert!(uses_deleted(maps, &replaced));
        assert!(!uses_deleted(maps, &HashSet::new()));
        assert!(uses_deleted(
            "7f00-7f10 r-xp 00000000 103:02 9 /usr/lib/qt6/plugins/kwin/effects/better blur.so (deleted)\n",
            &replaced
        ));
        // deleted, but not by this update (live overlay, an earlier one)
        assert!(!uses_deleted(
            "7f00-7f10 r-xp 00000000 00:1f 77 /usr/lib/libnm.so.0 (deleted)\n",
            &replaced
        ));
        assert!(!uses_deleted(
            "7f00-7f10 rw-s 00000000 00:01 9 /memfd:wayland (deleted)\n",
            &replaced
        ));
        assert!(!uses_deleted(
            "7f00-7f10 r-xp 00000000 103:02 123 /usr/lib/libssl.so.3\n",
            &replaced
        ));
    }

    #[test]
    fn maps_processes_to_services() {
        assert_eq!(
            system_unit("0::/system.slice/sshd.service\n").as_deref(),
            Some("sshd.service")
        );
        assert_eq!(
            system_unit("0::/user.slice/user-1000.slice/session-2.scope\n"),
            None
        );
        assert_eq!(
            system_unit("0::/system.slice/system-getty.slice/getty@tty1.service\n").as_deref(),
            Some("getty@tty1.service")
        );
    }
}
