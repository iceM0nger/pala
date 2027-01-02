//! Repos offered at the first run, and `pala repo check` / `pala repo setup`.
//!
//! An offer is a small file another package (or the admin) puts in
//! /usr/share/pala/repos.d or /etc/pala/repos.d:
//!
//! ```ini
//! [example]
//! about       = Example tools
//! server      = https://repo.example.org/$arch
//! key         = /usr/share/pacman/keyrings/example.gpg
//! fingerprint = 3F1E2A4B5C6D7E8F9A0B1C2D3E4F5A6B7C8D9E0F
//! access      = members   # ask first; default: open
//! ```
//!
//! pala asks once. A repo that does not answer, or that the user has no
//! access to, is written commented out: one dead repo in pacman.conf would
//! stop every `pala -Syu`.
use crate::repo;
use anyhow::{Result, bail};
use console::style;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Offer {
    pub name: String,
    pub about: String,
    pub server: String,
    pub key: Option<PathBuf>,
    pub fingerprint: Option<String>,
    pub siglevel: Option<String>,
    /// Only for some people: ask whether the user is one of them.
    pub members: bool,
}

impl Offer {
    fn siglevel(&self) -> &str {
        self.siglevel
            .as_deref()
            .unwrap_or("Required DatabaseOptional")
    }

    /// Why this offer cannot be used, if it cannot.
    fn problem(&self) -> Option<&'static str> {
        if !repo::valid_name(&self.name) {
            Some("bad repo name")
        } else if !repo::valid_server(&self.server) {
            Some("no usable server")
        } else if self.fingerprint.is_none() {
            Some("no fingerprint of the signing key")
        } else {
            None
        }
    }
}

fn parse(text: &str) -> Vec<Offer> {
    let mut out: Vec<Offer> = Vec::new();
    for l in text.lines().map(str::trim) {
        if l.starts_with('#') {
            continue;
        }
        if let Some(name) = l.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            out.push(Offer {
                name: name.trim().to_string(),
                ..Offer::default()
            });
            continue;
        }
        let (Some(o), Some((k, v))) = (out.last_mut(), l.split_once('=')) else {
            continue;
        };
        let v = v.split(" #").next().unwrap_or("").trim().to_string();
        match k.trim() {
            "about" => o.about = v,
            "server" => o.server = v,
            "key" => o.key = Some(v.into()),
            "fingerprint" => o.fingerprint = repo::fingerprint(&v),
            "siglevel" => o.siglevel = Some(v),
            "access" => o.members = v != "open",
            _ => {}
        }
    }
    out
}

/// All offers; a file in /etc replaces the one of the same name in /usr.
fn load() -> Vec<Offer> {
    let dirs: Vec<PathBuf> = match std::env::var_os("PALA_REPOS_DIR") {
        Some(d) => vec![d.into()],
        None => vec!["/usr/share/pala/repos.d".into(), "/etc/pala/repos.d".into()],
    };
    let mut files = std::collections::BTreeMap::new();
    for d in dirs {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            if e.path().extension().is_some_and(|x| x == "conf") {
                files.insert(e.file_name(), e.path());
            }
        }
    }
    files
        .values()
        .filter_map(|f| std::fs::read_to_string(f).ok())
        .flat_map(|t| parse(&t))
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub enum Probe {
    Ok,
    /// The server answers, but not to this user.
    Denied,
    /// No database there.
    Missing,
    Unreachable(String),
}

impl Probe {
    fn text(&self) -> String {
        match self {
            Probe::Ok => "ok".into(),
            Probe::Denied => "no access".into(),
            Probe::Missing => "no database there".into(),
            Probe::Unreachable(e) => format!("no answer ({e})"),
        }
    }
}

/// Is the repo's database there and readable? Downloads nothing.
fn probe(server: &str, name: &str, signed_db: bool) -> Probe {
    let base = server
        .replace("$repo", name)
        .replace("$arch", std::env::consts::ARCH);
    let base = base.trim_end_matches('/');
    if let Some(dir) = base.strip_prefix("file://") {
        let db = Path::new(dir).join(format!("{name}.db"));
        let sig = Path::new(dir).join(format!("{name}.db.sig"));
        return match std::fs::File::open(&db) {
            Ok(_) if signed_db && !sig.exists() => Probe::Missing,
            Ok(_) => Probe::Ok,
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => Probe::Denied,
            Err(_) => Probe::Missing,
        };
    }
    if !base.starts_with("http") {
        return Probe::Unreachable("only http, https and file can be checked".into());
    }
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(8))
        .user_agent(concat!("pala/", env!("CARGO_PKG_VERSION")))
        .build();
    match agent.head(&format!("{base}/{name}.db")).call() {
        Ok(_) => Probe::Ok,
        Err(ureq::Error::Status(401 | 403, _)) => Probe::Denied,
        Err(ureq::Error::Status(404, _)) => Probe::Missing,
        Err(ureq::Error::Status(c, _)) => Probe::Unreachable(format!("HTTP {c}")),
        Err(ureq::Error::Transport(t)) => Probe::Unreachable(t.kind().to_string()),
    }
}

/// The first of a repo's servers that passes (three at most), and a note on
/// the ones before it: some mirrors refuse every client but pacman itself.
fn probe_servers(servers: &[String], name: &str) -> (Probe, String) {
    let mut skipped: Vec<String> = Vec::new();
    let mut failed = None;
    for s in servers.iter().take(3) {
        let p = probe(s, name, false);
        if p == Probe::Ok {
            let note = if skipped.is_empty() {
                String::new()
            } else {
                format!("  (skipped {})", skipped.join(", "))
            };
            return (p, shown(s) + &note);
        }
        let host = crate::syncfail::host(s).unwrap_or(s);
        let host = host.rsplit('@').next().unwrap_or(host);
        skipped.push(format!("{host}: {}", p.text()));
        failed.get_or_insert((p, shown(s)));
    }
    failed.unwrap_or((Probe::Unreachable("no server set".into()), String::new()))
}

fn probe_offer(o: &Offer) -> Probe {
    let signed_db = !o.siglevel().contains("DatabaseOptional");
    probe(&o.server, &o.name, signed_db)
}

/// The address without a `user:password@` in it.
fn shown(server: &str) -> String {
    match server.split_once("://") {
        Some((scheme, rest)) => {
            let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
            let host = host.rsplit('@').next().unwrap_or(host);
            format!("{scheme}://{host}/{path}")
        }
        None => server.to_string(),
    }
}

/// `pala repo check`: does every repo answer? Changes nothing, needs no root.
pub fn check() -> Result<()> {
    let repos = crate::conf::PacConf::repos();
    let servers = crate::conf::PacConf::servers(repos.clone());
    let offers: Vec<Offer> = load()
        .into_iter()
        .filter(|o| !repos.contains(&o.name) && o.problem().is_none())
        .collect();
    let (on, off) = std::thread::scope(|s| {
        let on: Vec<_> = repos
            .iter()
            .map(|r| {
                let list = servers.get(r).map(Vec::as_slice).unwrap_or_default();
                s.spawn(move || probe_servers(list, r))
            })
            .collect();
        let off: Vec<_> = offers
            .iter()
            .map(|o| s.spawn(move || (probe_offer(o), shown(&o.server))))
            .collect();
        let wait = |v: Vec<std::thread::ScopedJoinHandle<'_, (Probe, String)>>| {
            v.into_iter()
                .map(|h| {
                    h.join()
                        .unwrap_or((Probe::Unreachable("check failed".into()), String::new()))
                })
                .collect::<Vec<_>>()
        };
        (wait(on), wait(off))
    });
    let width = repos
        .iter()
        .chain(offers.iter().map(|o| &o.name))
        .map(|n| n.len())
        .max()
        .unwrap_or(0);
    let row = |name: &str, p: &Probe, url: &str| {
        let (mark, text) = match p {
            Probe::Ok => (style("✓").green(), style(p.text()).green()),
            _ => (style("✗").red(), style(p.text()).red()),
        };
        println!(" {mark} {name:<width$}  {text}  {}", style(url).dim());
    };
    println!(
        "{} {}",
        style("::").blue().bold(),
        style("Repos in pacman.conf").bold()
    );
    for (r, (p, url)) in repos.iter().zip(&on) {
        row(r, p, url);
    }
    if !offers.is_empty() {
        println!(
            "\n{} {}",
            style("::").blue().bold(),
            style("Offered, not in use (sudo pala repo setup)").bold()
        );
        for (o, (p, url)) in offers.iter().zip(&off) {
            row(&o.name, p, url);
        }
    }
    println!("   {}", style("nothing was changed").dim());
    let bad = on.iter().filter(|(p, _)| *p != Probe::Ok).count();
    if bad > 0 {
        bail!("{bad} of {} repos did not pass", repos.len());
    }
    Ok(())
}

fn asked_file() -> PathBuf {
    crate::history::dir().join("repos-asked")
}

fn asked() -> Vec<String> {
    std::fs::read_to_string(asked_file())
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}

fn remember(name: &str) {
    let mut names = asked();
    if names.iter().any(|n| n == name) {
        return;
    }
    names.push(name.to_string());
    let f = asked_file();
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Err(e) = std::fs::write(&f, names.join("\n") + "\n") {
        crate::ui::warn(format!("cannot write {}: {e}", f.display()));
    }
}

/// Before the first sync: ask about repos that are offered and were never
/// asked about. Never stops the sync, and never asks without a terminal.
pub fn first_run(assume_yes: bool) {
    if assume_yes || !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        return;
    }
    let offers = load();
    if offers.is_empty() {
        return;
    }
    let (repos, asked) = (crate::conf::PacConf::repos(), asked());
    for o in offers {
        if repos.contains(&o.name) || asked.contains(&o.name) || o.problem().is_some() {
            continue;
        }
        if let Err(e) = ask(&o) {
            crate::ui::warn(format!("[{}] was not added: {e:#}", o.name));
        }
        remember(&o.name);
    }
}

/// `pala repo setup`: ask again about every offer not in use.
pub fn setup(dry_run: bool) -> Result<()> {
    let repos = crate::conf::PacConf::repos();
    let offers: Vec<Offer> = load()
        .into_iter()
        .filter(|o| !repos.contains(&o.name))
        .collect();
    if offers.is_empty() {
        println!(
            "{} No other repos are offered here.",
            style("::").blue().bold()
        );
        return Ok(());
    }
    if !dry_run {
        crate::ensure_root()?;
    }
    for o in &offers {
        if let Some(p) = o.problem() {
            crate::ui::warn(format!("the offer for [{}] is skipped: {p}", o.name));
        } else if dry_run {
            let p = probe_offer(o);
            let on = p == Probe::Ok;
            title(o);
            println!("   check    {}", p.text());
            let what = match (on, o.members) {
                (true, true) => "would ask whether you have access, then add it",
                (true, false) => "would ask, then add it",
                (false, _) => "would be added commented out",
            };
            println!("   {}", style(format!("dry run: {what}")).dim());
        } else {
            ask(o)?;
            remember(&o.name);
        }
    }
    Ok(())
}

fn title(o: &Offer) {
    let about = if o.about.is_empty() {
        String::new()
    } else {
        format!(": {}", o.about)
    };
    println!(
        "{} {}{about}",
        style("::").blue().bold(),
        style(format!("Repo [{}]", o.name)).bold()
    );
    println!("   server   {}", shown(&o.server));
    println!("   signing  {}", o.siglevel());
    println!(
        "   key      {}",
        o.fingerprint.as_deref().unwrap_or_default()
    );
}

fn ask(o: &Offer) -> Result<()> {
    title(o);
    let yes = if o.members {
        crate::ui::confirm_no("This repo is private. Do you have access to it?")?
    } else {
        crate::ui::confirm("Add this repo to pacman.conf?")?
    };
    let keys: Vec<String> = o.fingerprint.iter().cloned().collect();
    if !yes {
        if o.members {
            repo::append_off(&o.name, &o.server, o.siglevel())?;
            println!("   Left commented out in pacman.conf.");
        } else {
            println!("   Not added. To change your mind: sudo pala repo setup");
        }
        return Ok(());
    }
    let p = probe_offer(o);
    if p != Probe::Ok {
        repo::append_off(&o.name, &o.server, o.siglevel())?;
        crate::ui::warn(format!(
            "[{}]: {}. It is in pacman.conf, commented out, so updates keep working. \
             Once it answers: sudo pala repo setup",
            o.name,
            p.text()
        ));
        return Ok(());
    }
    repo::trust(&keys, o.key.as_deref())?;
    let saved = repo::append(&o.name, &o.server, o.siglevel(), &keys)?;
    println!(
        "{} [{}] added (old pacman.conf saved as {})",
        style("✔").green().bold(),
        o.name,
        saved.display()
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_offers() {
        let o = parse(
            "# tools\n[example]\nabout = Example tools\nserver = https://r.example/$arch\n\
             key = /k.gpg\nfingerprint = 3F1E2A4B5C6D7E8F9A0B1C2D3E4F5A6B7C8D9E0F\n\n\
             [private]\nserver = file:///srv/p/$arch\naccess = members # ask\nsiglevel = Required\n",
        );
        assert_eq!(o.len(), 2);
        assert_eq!(o[0].problem(), None);
        assert!(!o[0].members);
        assert_eq!(o[0].siglevel(), "Required DatabaseOptional");
        assert!(o[1].members);
        assert_eq!(o[1].siglevel(), "Required");
        // No key: never offered.
        assert!(o[1].problem().is_some());
    }

    #[test]
    fn probes_local_repos() {
        let d = std::env::temp_dir().join(format!("pala-offers-{}", std::process::id()));
        let arch = d.join(std::env::consts::ARCH);
        std::fs::create_dir_all(&arch).unwrap();
        let url = format!("file://{}/$arch", d.display());
        assert_eq!(probe(&url, "x", false), Probe::Missing);
        std::fs::write(arch.join("x.db"), "").unwrap();
        assert_eq!(probe(&url, "x", false), Probe::Ok);
        assert_eq!(probe(&url, "x", true), Probe::Missing);
        std::fs::write(arch.join("x.db.sig"), "").unwrap();
        assert_eq!(probe(&url, "x", true), Probe::Ok);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn hides_logins() {
        assert_eq!(
            shown("https://me:secret@r.example/a/$arch"),
            "https://r.example/a/$arch"
        );
        assert_eq!(shown("file:///srv/p"), "file:///srv/p");
    }
}
