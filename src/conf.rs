//! pacman configuration, read through `pacman-conf` so Include= and
//! repo overrides behave exactly as pacman sees them.
use anyhow::{Context, Result, bail};
use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Command;

/// Programs that take pacman's database lock.
const LOCK_HOLDERS: &[&str] = &[
    "pacman",
    "pacman-static",
    "pamac-daemon",
    "packagekitd",
    "octopi-helper",
];

/// The first running program that may hold the lock, as (pid, name).
fn package_manager_running() -> Option<(u32, String)> {
    let me = std::process::id();
    let dir = std::env::var_os("PALA_PROC")
        .map(PathBuf::from)
        .unwrap_or_else(|| "/proc".into());
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        let Ok(pid) = e.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        if pid == me {
            continue;
        }
        let Ok(comm) = std::fs::read_to_string(e.path().join("comm")) else {
            continue;
        };
        let comm = comm.trim();
        if LOCK_HOLDERS.contains(&comm) {
            return Some((pid, comm.to_string()));
        }
    }
    None
}

fn human_age(secs: u64) -> String {
    match secs {
        0..=59 => format!("{secs}s"),
        60..=3599 => format!("{} min", secs / 60),
        3600..=86399 => format!("{} h", secs / 3600),
        _ => format!("{} days", secs / 86400),
    }
}

pub struct PacConf {
    pub cache_dirs: Vec<PathBuf>,
    pub parallel: usize,
    pub db_path: PathBuf,
    /// IgnorePkg / IgnoreGroup from pacman.conf (globs allowed).
    pub ignore_pkg: Vec<String>,
    pub ignore_group: Vec<String>,
}

fn pacman_conf_bin() -> String {
    std::env::var("PALA_PACMAN_CONF").unwrap_or_else(|_| "pacman-conf".into())
}

fn query(args: &[&str]) -> Result<Vec<String>> {
    let out = Command::new(pacman_conf_bin())
        .args(args)
        .env("LC_ALL", "C")
        .output()
        .context("failed to run pacman-conf (is pacman installed?)")?;
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .collect())
}

impl PacConf {
    pub fn load() -> Result<Self> {
        let mut cache_dirs: Vec<PathBuf> = query(&["CacheDir"])?
            .into_iter()
            .map(PathBuf::from)
            .collect();
        if cache_dirs.is_empty() {
            cache_dirs.push("/var/cache/pacman/pkg/".into());
        }
        let parallel = query(&["ParallelDownloads"])?
            .first()
            .and_then(|v| v.parse().ok())
            .unwrap_or(1usize)
            .max(1);
        let db_path = query(&["DBPath"])?
            .into_iter()
            .next()
            .map(PathBuf::from)
            .unwrap_or_else(|| "/var/lib/pacman/".into());
        let split = |key: &str| -> Result<Vec<String>> {
            Ok(query(&[key])?
                .iter()
                .flat_map(|l| l.split([' ', ',']).map(str::to_string).collect::<Vec<_>>())
                .filter(|s| !s.is_empty())
                .collect())
        };
        Ok(Self {
            cache_dirs,
            parallel,
            db_path,
            ignore_pkg: split("IgnorePkg")?,
            ignore_group: split("IgnoreGroup")?,
        })
    }

    /// Mirrors for one repo, with $repo/$arch already expanded by pacman-conf.
    pub fn servers(repos: impl IntoIterator<Item = String>) -> HashMap<String, Vec<String>> {
        repos
            .into_iter()
            .map(|r| {
                let s = query(&["-r", &r, "Server"]).unwrap_or_default();
                (r, s)
            })
            .collect()
    }

    /// Repos in pacman.conf order.
    pub fn repos() -> Vec<String> {
        query(&["--repo-list"]).unwrap_or_default()
    }

    /// Make sure pacman's database lock is free before pala starts.
    ///
    /// - Another package manager is running: wait until it releases the lock.
    /// - Nothing is running: the lock is left over from a crash or a kill;
    ///   offer to remove it (automatically with `assume_yes`).
    pub fn ensure_unlocked(&self, assume_yes: bool) -> Result<()> {
        let lock = self.db_path.join("db.lck");
        if !lock.exists() {
            return Ok(());
        }
        if let Some((pid, name)) = package_manager_running() {
            let sp = crate::ui::spinner(&format!(
                "Waiting for {name} (pid {pid}) to release the database lock... (Ctrl+C to stop)"
            ));
            while lock.exists() && package_manager_running().is_some() {
                std::thread::sleep(std::time::Duration::from_millis(300));
            }
            sp.finish_and_clear();
            if !lock.exists() {
                println!(
                    "{} {name} finished, database unlocked",
                    console::style("::").blue().bold()
                );
                return Ok(());
            }
            // It exited without cleaning up: now a stale lock, handled below.
        }
        let age = std::fs::metadata(&lock)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .map(|d| format!(", {} old", human_age(d.as_secs())))
            .unwrap_or_default();
        crate::ui::warn(format!(
            "{} is left over (no package manager is running{age})",
            lock.display()
        ));
        if assume_yes || crate::ui::confirm("Remove the stale lock?")? {
            std::fs::remove_file(&lock)
                .with_context(|| format!("cannot remove {}", lock.display()))?;
            println!("{} Removed stale lock", console::style("::").blue().bold());
            Ok(())
        } else {
            bail!("the package database is locked ({})", lock.display())
        }
    }

    /// Is `filename` already in one of the cache dirs?
    pub fn cached(&self, filename: &str) -> Option<PathBuf> {
        self.cache_dirs
            .iter()
            .map(|d| d.join(filename))
            .find(|p| p.is_file())
    }

    /// Find the cached package file for an exact `name` + `version`.
    pub fn cached_version(&self, name: &str, version: &str) -> Option<PathBuf> {
        let prefix = format!("{name}-{version}-");
        for dir in &self.cache_dirs {
            let Ok(entries) = std::fs::read_dir(dir) else {
                continue;
            };
            for e in entries.flatten() {
                let f = e.file_name().to_string_lossy().into_owned();
                // name-version-arch.pkg.tar.*: the arch must not contain '-'.
                if let Some(rest) = f.strip_prefix(&prefix)
                    && let Some((arch, _)) = rest.split_once(".pkg.tar")
                    && !arch.contains('-')
                    && !f.ends_with(".sig")
                    && !f.ends_with(".part")
                {
                    return Some(e.path());
                }
            }
        }
        None
    }
}
