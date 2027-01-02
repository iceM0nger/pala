//! `pala repo`: add a third-party pacman repo (such as `[frostlion]`)
//! without editing pacman.conf by hand, list repos, remove one pala added.
//!
//! `pala repo add <name> --server <url> --key <fingerprint|file>`:
//! imports and locally signs the key (pacman-key), saves a backup of
//! pacman.conf, and appends the section at the end, so the repo has the
//! lowest priority: it can add packages, never replace core or extra ones.
//! Packages and the database must be signed by that key, unless
//! `--siglevel` says otherwise.
use anyhow::{Context, Result, bail};
use console::style;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Marks the sections pala wrote, so `pala repo remove` only removes those.
const MARK: &str = "# added by pala repo add";

/// Marks a section pala wrote commented out (no access, or no answer).
const OFF_MARK: &str = "# off: no access or no answer yet; to turn it on: sudo pala repo setup";
/// What 0.4.18 wrote, still recognized.
const OLD_OFF_MARK: &str = "# off: no access yet; to turn it on: sudo pala repo setup";

/// Repos pala knows by name. A repo without a public address yet (LAN
/// only, like [frostlion] before its beta) still needs `--server`.
fn known(name: &str) -> Option<&'static str> {
    match name {
        "frostlion" => Some("FrostLion OS tools (pala, ViRSHadmin, DLSS5-VKLayer ...)"),
        _ => None,
    }
}

pub fn conf_path() -> PathBuf {
    std::env::var_os("PALA_PACMAN_CONF_FILE")
        .map(PathBuf::from)
        .unwrap_or_else(|| "/etc/pacman.conf".into())
}

pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "-_".contains(c))
        && !matches!(name, "options" | "local")
}

pub fn valid_server(url: &str) -> bool {
    ["https://", "http://", "file://", "ftp://"]
        .iter()
        .any(|p| url.starts_with(p))
        && !url.contains(char::is_whitespace)
}

/// A 40-hex-digit OpenPGP fingerprint, spaces allowed.
pub fn fingerprint(s: &str) -> Option<String> {
    let f: String = s
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .trim_start_matches("0x")
        .to_uppercase();
    (f.len() == 40 && f.chars().all(|c| c.is_ascii_hexdigit())).then_some(f)
}

/// Fingerprints of the keys in a key file (gpg prints them without
/// importing anything).
fn file_fingerprints(file: &Path) -> Result<Vec<String>> {
    let out = Command::new("gpg")
        .args([
            "--batch",
            "--with-colons",
            "--import-options",
            "show-only",
            "--import",
        ])
        .arg(file)
        .output()
        .context("cannot run gpg to read the key file")?;
    let text = String::from_utf8_lossy(&out.stdout);
    let mut fprs = Vec::new();
    let mut primary = false;
    for l in text.lines() {
        let f: Vec<&str> = l.split(':').collect();
        match f.first() {
            Some(&"pub") => primary = true,
            Some(&"sub") => primary = false,
            Some(&"fpr") if primary => {
                if let Some(fp) = f.get(9).and_then(|s| fingerprint(s)) {
                    fprs.push(fp);
                }
                primary = false;
            }
            _ => {}
        }
    }
    if fprs.is_empty() {
        bail!("no OpenPGP key found in {}", file.display());
    }
    Ok(fprs)
}

/// The section pala appends.
fn section(name: &str, server: &str, siglevel: &str, keys: &[String], today: &str) -> String {
    let keys = if keys.is_empty() {
        String::new()
    } else {
        format!(", key {}", keys.join(" "))
    };
    format!("\n{MARK} {today}{keys}\n[{name}]\nSigLevel = {siglevel}\nServer = {server}\n")
}

/// pacman.conf without the section `[name]` that pala added; `None` when
/// there is no such section (or someone else wrote it).
fn without(text: &str, name: &str) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    let head = format!("[{name}]");
    let start = lines.iter().position(|l| l.trim() == head)?;
    // pala's mark sits right above the header.
    let mark = start
        .checked_sub(1)
        .filter(|&i| lines[i].starts_with(MARK))?;
    let end = lines[start + 1..]
        .iter()
        .position(|l| l.trim_start().starts_with('['))
        .map_or(lines.len(), |i| start + 1 + i);
    // Comments and blank lines right above the next section belong to it.
    let mut end = end;
    while end > start + 1 && end < lines.len() && {
        let l = lines[end - 1].trim_start();
        l.starts_with('#') || l.is_empty()
    } {
        end -= 1;
    }
    let mut first = mark;
    if first > 0 && lines[first - 1].trim().is_empty() {
        first -= 1; // the blank line pala put before it
    }
    let mut out: Vec<&str> = lines[..first].to_vec();
    out.extend_from_slice(&lines[end..]);
    let mut s = out.join("\n");
    s.push('\n');
    Some(s)
}

/// The commented-out section for a repo that cannot be used yet.
fn off_section(name: &str, server: &str, siglevel: &str) -> String {
    format!("\n{OFF_MARK}\n#[{name}]\n#SigLevel = {siglevel}\n#Server = {server}\n")
}

/// The text without the commented-out section pala wrote for `name`.
fn without_off(text: &str, name: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let head = format!("#[{name}]");
    let Some(mark) = lines
        .windows(2)
        .position(|w| (w[0] == OFF_MARK || w[0] == OLD_OFF_MARK) && w[1].trim() == head)
    else {
        return text.to_string();
    };
    let mut end = mark + 2;
    while end < lines.len()
        && (lines[end].starts_with("#SigLevel =") || lines[end].starts_with("#Server ="))
    {
        end += 1;
    }
    let first = mark - usize::from(mark > 0 && lines[mark - 1].trim().is_empty());
    let mut out = lines[..first].to_vec();
    out.extend_from_slice(&lines[end..]);
    out.join("\n") + "\n"
}

/// Put `add` at the end of pacman.conf, in place of a commented-out section
/// for the same repo. Returns the backup.
fn append_text(name: &str, add: &str) -> Result<PathBuf> {
    let conf = conf_path();
    let text = std::fs::read_to_string(&conf)
        .with_context(|| format!("cannot read {}", conf.display()))?;
    let saved = backup(&conf)?;
    let mut new = without_off(&text, name);
    if !new.ends_with('\n') {
        new.push('\n');
    }
    new.push_str(add);
    write(&conf, &new)?;
    Ok(saved)
}

pub fn append(name: &str, server: &str, siglevel: &str, keys: &[String]) -> Result<PathBuf> {
    let today = chrono::Local::now().format("%Y-%m-%d").to_string();
    append_text(name, &section(name, server, siglevel, keys, &today))
}

pub fn append_off(name: &str, server: &str, siglevel: &str) -> Result<()> {
    append_text(name, &off_section(name, server, siglevel)).map(|_| ())
}

/// Import the keys (from `file`, else from the keyserver) and sign them
/// locally. A key file must hold exactly the keys named.
pub fn trust(keys: &[String], file: Option<&Path>) -> Result<()> {
    if let Some(f) = file {
        let found = file_fingerprints(f)?;
        if found.len() != keys.len() || !found.iter().all(|k| keys.contains(k)) {
            bail!("{} does not hold the expected key", f.display());
        }
        pacman_key(&["--add", &f.to_string_lossy()])?;
    } else {
        for k in keys {
            pacman_key(&["--recv-keys", k])?;
        }
    }
    for k in keys {
        pacman_key(&["--lsign-key", k])?;
    }
    Ok(())
}

fn backup(conf: &Path) -> Result<PathBuf> {
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    // Never overwrite an older backup (two changes in one second).
    let to = (0..)
        .map(|i| match i {
            0 => PathBuf::from(format!("{}.pala-{stamp}", conf.display())),
            _ => PathBuf::from(format!("{}.pala-{stamp}-{i}", conf.display())),
        })
        .find(|p| !p.exists())
        .expect("a free name");
    std::fs::copy(conf, &to).with_context(|| format!("cannot back up {}", conf.display()))?;
    Ok(to)
}

/// Write the file next to it, then move it over: never half a pacman.conf.
fn write(conf: &Path, text: &str) -> Result<()> {
    let tmp = conf.with_extension("pala-new");
    std::fs::write(&tmp, text).with_context(|| format!("cannot write {}", tmp.display()))?;
    if let Ok(m) = std::fs::metadata(conf) {
        let _ = std::fs::set_permissions(&tmp, m.permissions());
    }
    std::fs::rename(&tmp, conf).with_context(|| format!("cannot replace {}", conf.display()))
}

fn pacman_key(args: &[&str]) -> Result<()> {
    let bin = std::env::var("PALA_PACMAN_KEY").unwrap_or_else(|_| "pacman-key".into());
    let st = Command::new(&bin)
        .args(args)
        .status()
        .with_context(|| format!("cannot run {bin}"))?;
    if !st.success() {
        bail!("{bin} {} failed", args.join(" "));
    }
    Ok(())
}

pub struct Add {
    pub name: String,
    pub server: Option<String>,
    pub key: Option<String>,
    pub siglevel: Option<String>,
    pub assume_yes: bool,
}

pub fn add(a: Add) -> Result<()> {
    let name = a.name.to_lowercase();
    if !valid_name(&name) {
        bail!("{:?} is not a usable repo name (a-z, 0-9, - and _)", a.name);
    }
    if crate::conf::PacConf::repos().contains(&name) {
        bail!("[{name}] is already in pacman.conf (pala repo list shows it)");
    }
    let Some(server) = a.server else {
        if known(&name).is_some() {
            bail!(
                "[{name}] has no public address yet: give its server, e.g.\n  \
                 pala repo add {name} --server 'http://<build server>/{name}/repo/$arch' --key <fingerprint or key file>"
            );
        }
        bail!("give the repo's address: pala repo add {name} --server <url> --key <key>");
    };
    if !valid_server(&server) {
        bail!("{server:?} is not a server address (http://, https://, file:// or ftp://)");
    }
    // The key: a fingerprint (fetched from the keyserver) or a key file.
    let (keys, key_file) = match a.key.as_deref() {
        None => (Vec::new(), None),
        Some(k) => match fingerprint(k) {
            Some(f) => (vec![f], None),
            None if Path::new(k).is_file() => {
                (file_fingerprints(Path::new(k))?, Some(PathBuf::from(k)))
            }
            None => bail!("--key {k:?} is neither a 40-digit fingerprint nor a key file"),
        },
    };
    let siglevel = match (a.siglevel, keys.is_empty()) {
        (Some(s), _) => s,
        (None, false) => "Required DatabaseOptional".to_string(),
        (None, true) => bail!(
            "without --key pacman could not check what [{name}] sends. Give the repo's \
             signing key (--key <fingerprint or file>), or, for an unsigned repo you \
             trust, say so: --siglevel 'Optional TrustAll'"
        ),
    };
    crate::ensure_root()?;

    let conf = conf_path();
    println!(
        "{} {} [{name}]{}",
        style("::").blue().bold(),
        style("Adding the repo").bold(),
        known(&name).map(|d| format!(": {d}")).unwrap_or_default()
    );
    println!("   server   {server}");
    println!("   signing  {siglevel}");
    for k in &keys {
        println!("   key      {k}  (imported and signed locally)");
    }
    println!(
        "   {}",
        style(format!(
            "at the end of {}: lowest priority, it cannot replace core/extra packages",
            conf.display()
        ))
        .dim()
    );
    if !a.assume_yes && !crate::ui::confirm("Add it?")? {
        println!("Nothing changed.");
        return Ok(());
    }
    trust(&keys, key_file.as_deref())?;
    let saved = append(&name, &server, &siglevel, &keys)?;
    println!(
        "{} [{name}] added (old pacman.conf saved as {})",
        style("✔").green().bold(),
        saved.display()
    );
    println!(
        "   Run {} to load it and update.",
        style("pala -Syu").bold()
    );
    Ok(())
}

pub fn remove(name: &str, assume_yes: bool) -> Result<()> {
    let conf = conf_path();
    let text = std::fs::read_to_string(&conf)
        .with_context(|| format!("cannot read {}", conf.display()))?;
    let Some(new) = without(&text, name) else {
        if crate::conf::PacConf::repos().iter().any(|r| r == name) {
            bail!(
                "[{name}] was not added by pala; to remove it, edit the file:\n  sudo nvim {}",
                conf.display()
            );
        }
        bail!("there is no [{name}] repo");
    };
    let keys: Vec<String> = text
        .lines()
        .zip(text.lines().skip(1))
        .find(|(_, next)| next.trim() == format!("[{name}]"))
        .and_then(|(mark, _)| mark.split_once(", key ").map(|(_, k)| k.to_string()))
        .map(|k| k.split_whitespace().map(String::from).collect())
        .unwrap_or_default();
    crate::ensure_root()?;
    if !assume_yes && !crate::ui::confirm(&format!("Remove [{name}] from {}?", conf.display()))? {
        println!("Nothing changed.");
        return Ok(());
    }
    let saved = backup(&conf)?;
    write(&conf, &new)?;
    println!(
        "{} [{name}] removed (old pacman.conf saved as {})",
        style("✔").green().bold(),
        saved.display()
    );
    println!(
        "   {}",
        style("Its packages stay installed: pala -Qm lists the ones no repo has now.").dim()
    );
    for k in keys {
        println!(
            "   {}",
            style(format!(
                "Its key is still trusted; to drop it: sudo pacman-key --delete {k}"
            ))
            .dim()
        );
    }
    Ok(())
}

pub fn list() -> Result<()> {
    let repos = crate::conf::PacConf::repos();
    let servers = crate::conf::PacConf::servers(repos.clone());
    let text = std::fs::read_to_string(conf_path()).unwrap_or_default();
    for r in &repos {
        let mine = text
            .lines()
            .zip(text.lines().skip(1))
            .any(|(m, h)| m.starts_with(MARK) && h.trim() == format!("[{r}]"));
        let first = servers
            .get(r)
            .and_then(|s| s.first())
            .cloned()
            .unwrap_or_default();
        println!(
            "{:<20} {}{}",
            style(r).bold(),
            style(first).dim(),
            if mine {
                style("  (added by pala)").cyan().to_string()
            } else {
                String::new()
            }
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONF: &str = "[options]\nArchitecture = auto\n\n[core]\nInclude = /etc/pacman.d/mirrorlist\n\n[extra]\nInclude = /etc/pacman.d/mirrorlist\n";

    #[test]
    fn checks_input() {
        assert!(valid_name("frostlion"));
        assert!(!valid_name("Frost Lion"));
        assert!(!valid_name("options"));
        assert!(!valid_name("a]b"));
        assert!(valid_server("http://10.0.0.1/frostlion/repo/$arch"));
        assert!(!valid_server("10.0.0.1/repo"));
        assert!(!valid_server("http://a b"));
        assert_eq!(
            fingerprint("0x3f1e 2a4b 5c6d 7e8f 9a0b 1c2d 3e4f 5a6b 7c8d 9e0f").as_deref(),
            Some("3F1E2A4B5C6D7E8F9A0B1C2D3E4F5A6B7C8D9E0F")
        );
        assert_eq!(fingerprint("ABCD1234"), None);
    }

    #[test]
    fn turns_a_commented_section_on() {
        let off = off_section("private", "file:///srv/p/$arch", "Required");
        assert!(off.lines().all(|l| l.is_empty() || l.starts_with('#')));
        let conf = format!("{CONF}{off}\n# mine\n[local-stuff]\nServer = file:///srv/repo\n");
        assert_eq!(
            without_off(&conf, "private"),
            format!("{CONF}\n# mine\n[local-stuff]\nServer = file:///srv/repo\n")
        );
        assert_eq!(without_off(&format!("{CONF}{off}"), "private"), CONF);
        assert_eq!(without_off(&conf, "other"), conf);
        let old = off.replace(OFF_MARK, OLD_OFF_MARK);
        assert_eq!(without_off(&format!("{CONF}{old}"), "private"), CONF);
        // Someone's own comment is not pala's to remove.
        let own = format!("{CONF}\n#[private]\n#Server = x\n");
        assert_eq!(without_off(&own, "private"), own);
    }

    #[test]
    fn adds_and_removes_its_own_section() {
        let fp = "3F1E2A4B5C6D7E8F9A0B1C2D3E4F5A6B7C8D9E0F".to_string();
        let add = section(
            "frostlion",
            "https://example.org/frostlion/$arch",
            "Required DatabaseOptional",
            std::slice::from_ref(&fp),
            "2026-12-23",
        );
        let conf = format!("{CONF}{add}");
        assert!(conf.ends_with(
            "\n# added by pala repo add 2026-12-23, key 3F1E2A4B5C6D7E8F9A0B1C2D3E4F5A6B7C8D9E0F\n[frostlion]\nSigLevel = Required DatabaseOptional\nServer = https://example.org/frostlion/$arch\n"
        ));
        assert_eq!(without(&conf, "frostlion").as_deref(), Some(CONF));
        // Not pala's: left alone.
        assert_eq!(without(CONF, "extra"), None);
        assert_eq!(without(CONF, "nothere"), None);
        // A section after pala's keeps its own comment.
        let more = format!("{conf}\n# my local repo\n[local-stuff]\nServer = file:///srv/repo\n");
        assert_eq!(
            without(&more, "frostlion").unwrap(),
            format!("{CONF}\n# my local repo\n[local-stuff]\nServer = file:///srv/repo\n")
        );
    }
}
