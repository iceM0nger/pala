//! After an upgrade: config files to merge (.pacnew / .pacsave), services
//! still running replaced code, and whether the running kernel is gone.
use console::style;
use std::collections::BTreeSet;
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

/// A process map that still uses a replaced file from /usr.
pub fn uses_deleted(maps: &str) -> bool {
    maps.lines().any(|l| {
        l.ends_with(" (deleted)")
            && l.split_whitespace()
                .nth(5)
                .is_some_and(|p| p.starts_with("/usr/"))
    })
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
pub fn stale_processes(proc_root: &Path) -> (BTreeSet<String>, usize) {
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
        if !uses_deleted(&maps) {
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

pub fn report() {
    if !crate::settings::settings().after_upgrade {
        return;
    }
    let blue = || style("::").blue().bold();
    let files = pacnew_files(Path::new("/etc"));
    if !files.is_empty() {
        println!(
            "\n{} {} {}",
            blue(),
            style("Config files to merge").bold(),
            style(format!("({})", files.len())).dim()
        );
        for f in &files {
            println!("   {}", f.display());
        }
        if crate::exec::which("pacdiff") {
            println!(
                "   {}",
                style("merge them with: sudo DIFFPROG=\"nvim -d\" pacdiff").dim()
            );
        }
    }
    let (units, others) = stale_processes(Path::new("/proc"));
    if !units.is_empty() || others > 0 {
        println!(
            "\n{} {} {}",
            blue(),
            style("Still running old code").bold(),
            style("(restart to use the update)").dim()
        );
        for u in &units {
            println!("   {u}");
        }
        if !units.is_empty() {
            let list: Vec<&str> = units.iter().map(String::as_str).collect();
            println!(
                "   {}",
                style(format!("sudo systemctl restart {}", list.join(" "))).dim()
            );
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
        let maps = "7f00-7f10 r-xp 00000000 103:02 123 /usr/lib/libssl.so.3 (deleted)\n";
        assert!(uses_deleted(maps));
        assert!(!uses_deleted(
            "7f00-7f10 rw-s 00000000 00:01 9 /memfd:wayland (deleted)\n"
        ));
        assert!(!uses_deleted(
            "7f00-7f10 r-xp 00000000 103:02 123 /usr/lib/libc.so.6\n"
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
