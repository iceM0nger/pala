//! pacman (ALPM) hooks: record transactions that pala did not run itself
//! (plain pacman, paru, yay, arch-update, pamac ...) into pala's history.
//!
//! `pala hook pre`  runs before every transaction and saves the installed versions.
//! `pala hook post` runs after it, compares, and records what changed.
//! pala marks its own pacman runs with PALA_TX, so they are not recorded twice.
use crate::history;
use crate::pacman;
use crate::plan::{Action, Change};
use crate::vercmp::vercmp;
use anyhow::{Context, Result, bail};
use console::style;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};

/// Set on pala's own pacman runs: pala records those itself.
pub const OWN_TX: &str = "PALA_TX";

pub const PRE_NAME: &str = "pala-pre.hook";
pub const POST_NAME: &str = "pala-post.hook";
/// Where the package puts the hooks; files with the same name in HookDir win.
const SYSTEM_HOOK_DIR: &str = "/usr/share/libalpm/hooks";
const DEFAULT_HOOK_DIR: &str = "/etc/pacman.d/hooks";

/// Package managers that drive pacman; shown as "via ..." in the history.
const FRONTENDS: &[&str] = &[
    "pala",
    "arch-update",
    "paru",
    "yay",
    "pikaur",
    "aura",
    "trizen",
    "pakku",
    "pamac",
    "pamac-daemon",
    "pamac-manager",
    "octopi",
    "octopi-helper",
    "packagekitd",
    "topgrade",
    "cachy-update",
];

#[derive(Serialize, Deserialize)]
struct Snapshot {
    /// The process running the transaction (pacman), to match pre with post.
    owner: u32,
    installed: HashMap<String, String>,
}

pub fn hook_file(exe: &str, when: &str) -> String {
    let (desc, needs_targets) = match when {
        "pre" => ("Saving installed versions for pala history...", ""),
        _ => ("Recording transaction in pala history...", "NeedsTargets\n"),
    };
    let when_key = if when == "pre" {
        "PreTransaction"
    } else {
        "PostTransaction"
    };
    format!(
        "# Installed by pala: records transactions from pacman, paru, yay,\n\
         # arch-update ... in `pala history`. Remove with `sudo pala hook uninstall`.\n\
         [Trigger]\n\
         Operation = Install\n\
         Operation = Upgrade\n\
         Operation = Remove\n\
         Type = Package\n\
         Target = *\n\
         \n\
         [Action]\n\
         Description = {desc}\n\
         When = {when_key}\n\
         Exec = {exe} hook {when}\n\
         {needs_targets}"
    )
}

fn snapshot_path() -> PathBuf {
    history::dir().join("pre-transaction.json")
}

fn own_tx() -> bool {
    std::env::var_os(OWN_TX).is_some()
}

/// Before the transaction: remember what is installed.
pub fn pre() -> Result<()> {
    if own_tx() {
        return Ok(());
    }
    let snap = Snapshot {
        owner: parent_pid(std::process::id()).unwrap_or(0),
        installed: pacman::installed_versions()?,
    };
    let p = snapshot_path();
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&p, serde_json::to_vec(&snap)?)
        .with_context(|| format!("cannot write {}", p.display()))
}

/// After the transaction: compare with the snapshot and record the changes.
pub fn post() -> Result<()> {
    let p = snapshot_path();
    if own_tx() {
        let _ = std::fs::remove_file(&p);
        return Ok(());
    }
    let mut input = String::new();
    let _ = std::io::stdin().read_to_string(&mut input);
    let targets: HashSet<String> = input.split_whitespace().map(str::to_string).collect();

    let snap: Snapshot = match std::fs::read(&p) {
        Ok(data) => serde_json::from_slice(&data).context("corrupt pre-transaction snapshot")?,
        // pala was just installed: pacman looked for pre-transaction hooks
        // before pala-pre.hook existed, so there is nothing to compare with.
        Err(_) if installs_pala(&targets) => return Ok(()),
        Err(_) => bail!("no snapshot from `pala hook pre`, nothing recorded"),
    };
    let _ = std::fs::remove_file(&p);
    let owner = parent_pid(std::process::id()).unwrap_or(0);
    if snap.owner != owner {
        bail!("snapshot belongs to another transaction, nothing recorded");
    }

    let after = pacman::installed_versions()?;
    let sync = pacman::sync_versions();
    let changes = diff(&snap.installed, &after, &targets, &sync);
    if changes.is_empty() {
        return Ok(());
    }
    let label = caller_label(owner);
    let n = changes.len();
    let id = history::record(&label, changes)?;
    println!(
        "{} saved as pala history #{id} ({n} package{})",
        style("::").blue().bold(),
        if n == 1 { "" } else { "s" }
    );
    Ok(())
}

/// The transaction installs or upgrades pala itself.
fn installs_pala(targets: &HashSet<String>) -> bool {
    ["pala", "pala-pacman", "pala-bin", "pala-git"]
        .iter()
        .any(|n| targets.contains(*n))
}

/// What changed between two `name -> version` maps.
/// A target whose version did not change was reinstalled.
pub fn diff(
    before: &HashMap<String, String>,
    after: &HashMap<String, String>,
    targets: &HashSet<String>,
    sync: &HashMap<String, (String, String)>,
) -> Vec<Change> {
    let names: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
    let repo_of = |name: &str, version: &str| match sync.get(name) {
        Some((repo, v)) if v == version => repo.clone(),
        _ => "local".to_string(),
    };
    let mut out = Vec::new();
    for name in names {
        let (old, new) = (before.get(name), after.get(name));
        let action = match (old, new) {
            (None, Some(_)) => Action::Install,
            (Some(_), None) => Action::Remove,
            (Some(o), Some(n)) => match vercmp(n, o) {
                Ordering::Greater => Action::Upgrade,
                Ordering::Less => Action::Downgrade,
                Ordering::Equal if targets.contains(name) => Action::Reinstall,
                Ordering::Equal => continue,
            },
            (None, None) => continue,
        };
        let repo = match new {
            Some(v) => repo_of(name, v),
            None => "local".to_string(),
        };
        out.push(Change {
            name: name.clone(),
            action,
            old_version: old.cloned(),
            new_version: new.cloned(),
            repo,
            dl_size: 0,
            url: None,
            cached: false,
            isize_old: 0,
            isize_new: 0,
        });
    }
    out
}

/// "pacman -Syu · via arch-update › paru", from the process tree.
fn caller_label(owner: u32) -> String {
    let proc_root = Path::new("/proc");
    let mut cmd = read_cmdline(proc_root, owner)
        .map(|args| shorten(&args))
        .unwrap_or_else(|| "pacman".to_string());
    let comm = read_comm(proc_root, owner).unwrap_or_default();
    if comm.starts_with("pamac") || comm == "packagekitd" {
        cmd = comm.clone(); // libalpm directly, no pacman command line
    }
    let mut via: Vec<String> = Vec::new();
    let mut pid = parent_pid(owner);
    let mut hops = 0;
    while let Some(p) = pid {
        if p <= 1 || hops > 32 {
            break;
        }
        if let Some(c) = read_comm(proc_root, p) {
            let name = frontend_name(proc_root, p, &c);
            if let Some(name) = name
                && !via.contains(&name)
                && name != cmd
            {
                via.push(name);
            }
        }
        pid = parent_pid(p);
        hops += 1;
    }
    via.reverse(); // outermost first
    if via.is_empty() {
        cmd
    } else {
        format!("{cmd} · via {}", via.join(" › "))
    }
}

/// A known frontend's name. Scripts (arch-update is bash) show up as their
/// interpreter, so look at the script path in the command line too.
fn frontend_name(proc_root: &Path, pid: u32, comm: &str) -> Option<String> {
    if FRONTENDS.contains(&comm) {
        return Some(comm.to_string());
    }
    let args = read_cmdline(proc_root, pid)?;
    args.iter().take(3).find_map(|a| {
        let base = a.rsplit('/').next().unwrap_or(a);
        FRONTENDS.contains(&base).then(|| base.to_string())
    })
}

/// pacman's command line, without file paths and with options kept short.
pub fn shorten(args: &[String]) -> String {
    // A script started through its interpreter: name the script.
    let interp = |a: &String| {
        let base = a.rsplit('/').next().unwrap_or(a);
        matches!(base, "bash" | "sh" | "zsh" | "dash" | "python" | "python3")
    };
    let args = match args.first() {
        Some(first) if args.len() > 1 && interp(first) => &args[1..],
        _ => args,
    };
    let Some((cmd, rest)) = args.split_first() else {
        return String::new();
    };
    let mut out = vec![cmd.rsplit('/').next().unwrap_or(cmd).to_string()];
    let mut pkgs: Vec<String> = Vec::new();
    for a in rest {
        let a = a.as_str();
        // Noise frontends add, not what the transaction did.
        if a == "--"
            || a.starts_with("--color")
            || matches!(a, "--noconfirm" | "--confirm" | "--noprogressbar")
        {
            continue;
        }
        let op = match a {
            "--sync" => "-S",
            "--upgrade" => "-U",
            "--remove" => "-R",
            "--database" => "-D",
            "--query" => "-Q",
            "--files" => "-F",
            _ => "",
        };
        if !op.is_empty() {
            out.push(op.to_string());
        } else if a.contains(".pkg.tar") || ends_with_arch(a) {
            pkgs.push(package_name(a));
        } else if a.starts_with('-') {
            out.push(a.to_string());
        } else {
            pkgs.push(a.rsplit('/').next().unwrap_or(a).to_string());
        }
    }
    const SHOWN: usize = 3;
    let more = pkgs.len().saturating_sub(SHOWN);
    out.extend(pkgs.into_iter().take(SHOWN));
    if more > 0 {
        out.push(format!("+{more} more"));
    }
    let mut s = out.join(" ");
    if s.chars().count() > 70 {
        s = s.chars().take(69).collect::<String>() + "…";
    }
    s
}

/// A package file name cut short after its architecture ("...-1-x86_64.").
fn ends_with_arch(a: &str) -> bool {
    let a = a.trim_end_matches('.');
    a.rsplit('-').next().is_some_and(|arch| {
        matches!(
            arch,
            "any" | "x86_64" | "x86_64_v2" | "x86_64_v3" | "x86_64_v4" | "aarch64" | "i686"
        )
    }) && a.matches('-').count() >= 3
}

/// "/cache/freerdp-git-3.34.1.r261.gb761b3b-1-x86_64.pkg.tar.zst" -> "freerdp-git"
pub fn package_name(file: &str) -> String {
    let base = file.rsplit('/').next().unwrap_or(file);
    let stem = base
        .split(".pkg.tar")
        .next()
        .unwrap_or(base)
        .trim_end_matches('.');
    // name-pkgver-pkgrel-arch: drop the last three fields.
    let parts: Vec<&str> = stem.rsplitn(4, '-').collect();
    if parts.len() == 4 {
        parts[3].to_string()
    } else {
        stem.to_string()
    }
}

fn read_comm(root: &Path, pid: u32) -> Option<String> {
    let s = std::fs::read_to_string(root.join(pid.to_string()).join("comm")).ok()?;
    Some(s.trim().to_string())
}

fn read_cmdline(root: &Path, pid: u32) -> Option<Vec<String>> {
    let raw = std::fs::read(root.join(pid.to_string()).join("cmdline")).ok()?;
    let args: Vec<String> = raw
        .split(|b| *b == 0)
        .filter(|a| !a.is_empty())
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .collect();
    (!args.is_empty()).then_some(args)
}

/// Parent of a process, from /proc/<pid>/stat (the field after the
/// parenthesised name, which may itself contain spaces).
fn parent_pid(pid: u32) -> Option<u32> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_whitespace().nth(1)?.parse().ok()
}

fn hook_dir() -> PathBuf {
    let out = std::process::Command::new(
        std::env::var("PALA_PACMAN_CONF").unwrap_or_else(|_| "pacman-conf".into()),
    )
    .arg("HookDir")
    .output();
    if let Ok(o) = out
        && let Some(first) = String::from_utf8_lossy(&o.stdout).lines().next()
        && !first.trim().is_empty()
    {
        return PathBuf::from(first.trim());
    }
    DEFAULT_HOOK_DIR.into()
}

/// Write the hooks into HookDir (for installs without the package).
pub fn install() -> Result<()> {
    let exe = std::env::current_exe().context("cannot find the pala binary")?;
    let exe = exe.to_string_lossy();
    let dir = hook_dir();
    std::fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    for (name, when) in [(PRE_NAME, "pre"), (POST_NAME, "post")] {
        let p = dir.join(name);
        std::fs::write(&p, hook_file(&exe, when))
            .with_context(|| format!("cannot write {}", p.display()))?;
        println!("{} installed {}", style("::").blue().bold(), p.display());
    }
    println!("Transactions from pacman, paru, yay, arch-update ... now show in `pala history`.");
    Ok(())
}

pub fn uninstall() -> Result<()> {
    let dir = hook_dir();
    let mut removed = 0;
    for name in [PRE_NAME, POST_NAME] {
        let p = dir.join(name);
        if p.exists() {
            std::fs::remove_file(&p).with_context(|| format!("cannot remove {}", p.display()))?;
            println!("{} removed {}", style("::").blue().bold(), p.display());
            removed += 1;
        }
    }
    if removed == 0 {
        println!("No pala hooks in {}.", dir.display());
    }
    if Path::new(SYSTEM_HOOK_DIR).join(POST_NAME).exists() {
        println!(
            "{} the pala package also ships hooks in {SYSTEM_HOOK_DIR}; to turn them off, run:\n  \
             sudo ln -sf /dev/null {}/{PRE_NAME}\n  sudo ln -sf /dev/null {}/{POST_NAME}",
            style("note:").yellow().bold(),
            dir.display(),
            dir.display()
        );
    }
    Ok(())
}

/// Where the hooks are and whether they are active.
pub fn status() -> Result<()> {
    let dir = hook_dir();
    let mut active = false;
    for d in [dir.as_path(), Path::new(SYSTEM_HOOK_DIR)] {
        for name in [PRE_NAME, POST_NAME] {
            let p = d.join(name);
            if std::fs::symlink_metadata(&p).is_err() {
                continue;
            }
            let masked = std::fs::read_link(&p).is_ok_and(|t| t == Path::new("/dev/null"));
            let state = if masked {
                style("masked").yellow()
            } else {
                active = true;
                style("active").green()
            };
            println!("{} {}  {state}", style("::").blue().bold(), p.display());
        }
    }
    if !active {
        println!("pala hooks are not installed. Run `sudo pala hook install`.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(items: &[(&str, &str)]) -> HashMap<String, String> {
        items
            .iter()
            .map(|(n, v)| (n.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn diffs_transactions() {
        let before = map(&[
            ("bash", "5.2-1"),
            ("gone", "1.0-1"),
            ("mesa", "25.0-1"),
            ("same", "1-1"),
            ("re", "2-1"),
            ("freerdp-git", "3.34.1.r135-1"),
        ]);
        let after = map(&[
            ("bash", "5.3-1"),
            ("new", "0.1-1"),
            ("mesa", "24.9-1"),
            ("same", "1-1"),
            ("re", "2-1"),
            ("freerdp-git", "3.34.1.r140-1"),
        ]);
        let targets: HashSet<String> = ["re", "bash"].iter().map(|s| s.to_string()).collect();
        let mut sync = HashMap::new();
        sync.insert(
            "bash".to_string(),
            ("core".to_string(), "5.3-1".to_string()),
        );
        sync.insert(
            "new".to_string(),
            ("extra".to_string(), "0.2-1".to_string()),
        );
        let c = diff(&before, &after, &targets, &sync);
        let got: Vec<(&str, Action, &str)> = c
            .iter()
            .map(|c| (c.name.as_str(), c.action, c.repo.as_str()))
            .collect();
        assert_eq!(
            got,
            vec![
                ("bash", Action::Upgrade, "core"),
                ("freerdp-git", Action::Upgrade, "local"),
                ("gone", Action::Remove, "local"),
                ("mesa", Action::Downgrade, "local"),
                ("new", Action::Install, "local"), // version differs from the repo
                ("re", Action::Reinstall, "local"),
            ]
        );
        assert_eq!(c[2].new_version, None);
        assert_eq!(c[0].old_version.as_deref(), Some("5.2-1"));
    }

    #[test]
    fn knows_its_own_install() {
        let t = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<HashSet<_>>();
        assert!(installs_pala(&t(&["pala-pacman", "bash"])));
        assert!(!installs_pala(&t(&["palapeli", "bash"])));
    }

    #[test]
    fn hook_files_match_packaged_copies() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("packaging/hooks");
        for (name, when) in [(PRE_NAME, "pre"), (POST_NAME, "post")] {
            let shipped = std::fs::read_to_string(dir.join(name)).unwrap();
            assert_eq!(shipped, hook_file("/usr/bin/pala", when), "{name}");
        }
    }

    #[test]
    fn shortens_command_lines() {
        let args: Vec<String> = [
            "/usr/bin/pacman",
            "-U",
            "--noconfirm",
            "/home/u/.cache/paru/clone/freerdp-git/freerdp-git-3.34-1-x86_64.pkg.tar.zst",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(shorten(&args), "pacman -U freerdp-git");
        let paru: Vec<String> = [
            "pacman",
            "--upgrade",
            "--color=always",
            "--noconfirm",
            "--",
            "/home/u/.cache/paru/clone/psmoveapi-git/psmoveapi-git-4.0.12.206.g256b629-1-x86_64.pkg.tar.zst",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(shorten(&paru), "pacman -U psmoveapi-git");
        let many: Vec<String> = ["pacman", "-S", "--needed", "a", "b", "c", "d", "e"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(shorten(&many), "pacman -S --needed a b c +2 more");
        let script: Vec<String> = ["/bin/bash", "/usr/bin/pacman", "-Syu"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert_eq!(shorten(&script), "pacman -Syu");
    }

    #[test]
    fn finds_frontends_in_process_tree() {
        let root = std::env::temp_dir().join(format!("pala-proc-{}", std::process::id()));
        let mk = |pid: u32, comm: &str, cmdline: &[&str]| {
            let d = root.join(pid.to_string());
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("comm"), format!("{comm}\n")).unwrap();
            std::fs::write(d.join("cmdline"), cmdline.join("\0") + "\0").unwrap();
        };
        mk(10, "bash", &["/bin/bash", "/usr/bin/arch-update"]);
        mk(11, "paru", &["paru", "-Syu"]);
        mk(12, "zsh", &["-zsh"]);
        assert_eq!(
            frontend_name(&root, 10, "bash").as_deref(),
            Some("arch-update")
        );
        assert_eq!(frontend_name(&root, 11, "paru").as_deref(), Some("paru"));
        assert_eq!(frontend_name(&root, 12, "zsh"), None);
        let _ = std::fs::remove_dir_all(&root);
    }
}
