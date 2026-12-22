//! The AUR, without paru or yay: package info from the AUR web API, updates
//! of the installed foreign packages (`-git` ones included), and the
//! dependency plan for builds. Building is in `aurbuild`.
use crate::conf::PacConf;
use crate::plan::{Action, Change, Step};
use crate::settings::settings;
use crate::vercmp::vercmp;
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::process::{Command, Stdio};

/// Marks the AUR step in a transaction (it is not a pacman operation).
pub const AUR_OP: &str = "--aur";

/// Shown as the new version of a `-git` package whose source has new commits.
pub const LATEST_COMMIT: &str = "latest-commit";

pub fn is_aur(step: &Step) -> bool {
    step.op.first().is_some_and(|o| o == AUR_OP)
}

pub fn enabled() -> bool {
    settings().aur
}

pub fn base_url() -> String {
    std::env::var("PALA_AUR_URL").unwrap_or_else(|_| "https://aur.archlinux.org".into())
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout(std::time::Duration::from_secs(20))
        .build()
}

/// One package as the AUR web API (RPC v5) describes it.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "PascalCase", default)]
pub struct Pkg {
    pub name: String,
    pub package_base: String,
    pub version: String,
    pub depends: Vec<String>,
    pub make_depends: Vec<String>,
    pub check_depends: Vec<String>,
    pub provides: Vec<String>,
    pub out_of_date: Option<i64>,
    pub maintainer: Option<String>,
    pub submitter: Option<String>,
    pub co_maintainers: Vec<String>,
    pub num_votes: u64,
    pub popularity: f64,
    pub description: Option<String>,
}

#[derive(Deserialize)]
struct Reply {
    #[serde(default)]
    results: Vec<Pkg>,
    #[serde(rename = "type")]
    kind: String,
    error: Option<String>,
}

fn rpc(req: ureq::Request) -> Result<Vec<Pkg>> {
    let body = req
        .call()
        .context("cannot reach the AUR (aur.archlinux.org)")?
        .into_string()?;
    let reply: Reply = serde_json::from_str(&body).context("unexpected reply from the AUR")?;
    if reply.kind == "error" {
        bail!("AUR: {}", reply.error.unwrap_or_default());
    }
    Ok(reply.results)
}

/// Info for these package names; names the AUR does not have are missing
/// from the map.
pub fn info(names: &[String]) -> Result<HashMap<String, Pkg>> {
    let mut out = HashMap::new();
    for chunk in names.chunks(100) {
        let req = chunk.iter().fold(
            agent().get(&format!("{}/rpc/v5/info", base_url())),
            |r, n| r.query("arg[]", n),
        );
        for p in rpc(req)? {
            out.insert(p.name.clone(), p);
        }
    }
    Ok(out)
}

fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// The AUR package that provides `dep` (by name or `provides`), preferring
/// the one with that exact name, then the most voted.
fn provider(dep: &str) -> Result<Option<Pkg>> {
    if let Some(p) = info(&[dep.to_string()])?.remove(dep) {
        return Ok(Some(p));
    }
    let url = format!("{}/rpc/v5/search/{}", base_url(), encode(dep));
    let mut found = rpc(agent().get(&url).query("by", "provides"))?;
    found.sort_by_key(|p| std::cmp::Reverse(p.num_votes));
    let Some(best) = found.into_iter().next() else {
        return Ok(None);
    };
    Ok(info(std::slice::from_ref(&best.name))?.remove(&best.name))
}

/// Search names and descriptions for one word.
pub fn search(word: &str) -> Result<Vec<Pkg>> {
    let url = format!("{}/rpc/v5/search/{}", base_url(), encode(word));
    rpc(agent().get(&url).query("by", "name-desc")).map_err(|e| {
        if format!("{e:#}").contains("Too many") {
            anyhow::anyhow!("AUR: too many results for {word:?}, search for something longer")
        } else {
            e
        }
    })
}

/// `name old -> new` lines, as printed by `checkupdates` (and paru/yay).
/// Ignored packages are skipped.
pub fn parse_updates(text: &str) -> Vec<(String, String, String)> {
    text.lines()
        .filter(|l| !l.contains("[ignored]"))
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            match f.as_slice() {
                [name, old, "->", new, ..] => {
                    Some((name.to_string(), old.to_string(), new.to_string()))
                }
                _ => None,
            }
        })
        .collect()
}

/// Installed packages that are in no sync repo: `pacman -Qm`.
pub fn foreign() -> Result<Vec<(String, String)>> {
    let out = crate::pacman::command()
        .args(["-Qm"])
        .env("LC_ALL", "C")
        .stderr(Stdio::null())
        .output()
        .context("failed to run pacman -Qm")?;
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let (n, v) = l.split_once(' ')?;
            Some((n.to_string(), v.trim().to_string()))
        })
        .collect())
}

fn is_devel(name: &str) -> bool {
    name.ends_with("-git")
}

/// Git sources of a .SRCINFO that follow a branch (pinned commits and tags
/// never change): (url, ref), ref being "HEAD" or a branch name.
pub fn git_sources(srcinfo: &str) -> Vec<(String, String)> {
    srcinfo
        .lines()
        .filter_map(|l| {
            let (key, value) = l.trim().split_once(" = ")?;
            if key != "source" && !key.starts_with("source_") {
                return None;
            }
            let value = value.split_once("::").map_or(value, |(_, v)| v);
            let rest = value.strip_prefix("git+")?;
            let (url, fragment) = rest.split_once('#').unwrap_or((rest, ""));
            let url = url.split_once('?').map_or(url, |(u, _)| u).to_string();
            let fragment = fragment.split_once('?').map_or(fragment, |(f, _)| f);
            let reference = match fragment.split_once('=') {
                Some(("branch", b)) => b.to_string(),
                Some(_) => return None,
                None => "HEAD".to_string(),
            };
            Some((url, reference))
        })
        .collect()
}

/// The commit in a version like `3.34.1.r335.g67f8327-1` (`git describe`).
pub fn version_commit(version: &str) -> Option<&str> {
    let i = version.rfind(".g").or_else(|| version.rfind("_g"))? + 2;
    let hash: &str = version[i..].split(['-', '.', '_']).next()?;
    (hash.len() >= 7 && hash.chars().all(|c| c.is_ascii_hexdigit())).then_some(hash)
}

fn remote_head(url: &str, reference: &str) -> Option<String> {
    let out = Command::new("timeout")
        .args(["20", "git", "ls-remote", url, reference])
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().next())
        .map(str::to_string)
}

/// The commit pala last built from this source: makepkg keeps a bare clone
/// of every git source next to the PKGBUILD.
fn built_commit(base: &str, url: &str, reference: &str) -> Option<String> {
    let name = url.trim_end_matches('/').rsplit('/').next()?;
    let name = name.strip_suffix(".git").unwrap_or(name);
    let dir = crate::aurbuild::root()?.join(base).join(name);
    if !dir.is_dir() {
        return None;
    }
    let out = Command::new("git")
        .arg("--git-dir")
        .arg(dir)
        .args(["rev-parse", "--verify", "-q", reference])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Has the upstream of this `-git` package moved since it was built?
/// None when that cannot be told (it is then not offered as an update).
fn devel_outdated(base: &str, version: &str) -> Option<bool> {
    let url = format!(
        "{}/cgit/aur.git/plain/.SRCINFO?h={}",
        base_url(),
        encode(base)
    );
    let srcinfo = agent().get(&url).call().ok()?.into_string().ok()?;
    let (src, reference) = git_sources(&srcinfo).into_iter().next()?;
    let remote = remote_head(&src, &reference)?;
    if let Some(built) = built_commit(base, &src, &reference) {
        return Some(built != remote);
    }
    let installed = version_commit(version)?;
    Some(!remote.starts_with(installed))
}

/// Pending AUR updates: (name, installed, new). Packages in `held`, in
/// IgnorePkg, or not in the AUR at all are left out.
pub fn updates(held: &[String]) -> Result<Vec<(String, String, String)>> {
    let installed = foreign()?;
    if installed.is_empty() {
        return Ok(vec![]);
    }
    let ignore = PacConf::load().map(|c| c.ignore_pkg).unwrap_or_default();
    let skip = |n: &str| {
        held.iter().any(|h| h == n) || ignore.iter().any(|g| crate::pacman::glob_match(g, n))
    };
    let names: Vec<String> = installed.iter().map(|(n, _)| n.clone()).collect();
    let aur = info(&names)?;
    let mut out = Vec::new();
    let mut devel = Vec::new();
    for (name, old) in &installed {
        let Some(p) = aur.get(name) else { continue };
        if skip(name) {
            continue;
        }
        if vercmp(&p.version, old) == Ordering::Greater {
            out.push((name.clone(), old.clone(), p.version.clone()));
        } else if is_devel(name) {
            devel.push((name.clone(), old.clone(), p.package_base.clone()));
        }
    }
    if !devel.is_empty() && crate::exec::which("git") {
        let moved: Vec<(String, String)> = std::thread::scope(|s| {
            let jobs: Vec<_> = devel
                .iter()
                .map(|(n, v, b)| s.spawn(move || (n, v, devel_outdated(b, v))))
                .collect();
            jobs.into_iter()
                .filter_map(|j| j.join().ok())
                .filter(|(_, _, moved)| *moved == Some(true))
                .map(|(n, v, _)| (n.clone(), v.clone()))
                .collect()
        });
        for (n, v) in moved {
            out.push((n, v, LATEST_COMMIT.into()));
        }
    }
    out.sort();
    Ok(out)
}

/// `-Qua` as paru and yay have it (pacman has no `-a`): `-Qua`, `-Qau`,
/// `-Quaq`, `-Qu -a`, `--query --upgrades --aur` ... with no targets.
/// Returns whether to print names only (`q`).
pub fn qua_args(raw: &[String]) -> Option<bool> {
    let mut flags = String::new();
    for a in raw {
        match a.as_str() {
            "--query" => flags.push('Q'),
            "--upgrades" => flags.push('u'),
            "--aur" | "--foreign" => flags.push('a'),
            "--quiet" => flags.push('q'),
            _ if a.starts_with('-') && !a.starts_with("--") => flags.push_str(&a[1..]),
            _ => return None,
        }
    }
    let ok = flags.contains('Q')
        && flags.contains('u')
        && flags.contains('a')
        && flags.chars().all(|c| "Quaq".contains(c));
    ok.then(|| flags.contains('q'))
}

/// `pala -Qua`: pending AUR updates, `name old -> new` (names only with
/// `q`), exit status 1 when there are none, like `pacman -Qu`.
pub fn print_updates(quiet: bool) -> Result<()> {
    let updates = updates(&[])?;
    for (name, old, new) in &updates {
        if quiet {
            println!("{name}");
        } else {
            let th = crate::theme::theme();
            println!(
                "{} {} {} {}",
                th.name.paint(name, true),
                th.old_version.paint(old, false),
                th.arrow.paint("->", false),
                if new == LATEST_COMMIT {
                    th.new_version.paint(new, false)
                } else {
                    crate::ui::version_field_text(old, new)
                }
            );
        }
    }
    if updates.is_empty() {
        std::process::exit(1);
    }
    Ok(())
}

/// The package name in a dependency: `audit=4.2.2` -> `audit`.
pub fn dep_name(dep: &str) -> &str {
    dep.split(['<', '>', '=']).next().unwrap_or(dep)
}

/// Dependencies nothing installed satisfies: `pacman -T`.
fn unsatisfied(deps: &[String]) -> Result<Vec<String>> {
    if deps.is_empty() {
        return Ok(vec![]);
    }
    let out = crate::pacman::command()
        .arg("-T")
        .arg("--")
        .args(deps)
        .stderr(Stdio::null())
        .output()
        .context("failed to run pacman -T")?;
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::to_string)
        .collect())
}

/// The repo package that satisfies `dep`, if any.
pub fn repo_provider(dep: &str) -> Option<String> {
    let out = crate::pacman::command()
        .args(["-Sp", "-dd", "--print-format", "%n", "--", dep])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()
        .map(str::to_string)
}

/// One PKGBUILD to build, and the packages to install from it.
#[derive(Debug, Clone, PartialEq)]
pub struct Build {
    pub base: String,
    pub pkgs: Vec<String>,
    pub version: String,
    /// Another build needs it installed first.
    pub needed_by_later: bool,
    /// The builds (pkgbases) it needs installed first.
    pub needs: Vec<String>,
}

/// What an AUR transaction does.
#[derive(Debug, Clone, Default)]
pub struct AurPlan {
    /// In build order: dependencies first.
    pub builds: Vec<Build>,
    /// Repo packages to install (as dependencies) before building.
    pub repo_deps: Vec<String>,
    /// Installed repo packages whose new version the AUR packages need, or
    /// that wait for them (a blocked upgrade): installed in the same
    /// transaction as the AUR packages.
    pub with: Vec<String>,
    /// Packages the user asked for, and the installed ones being updated:
    /// everything else built is a new dependency (installed as such).
    pub explicit: BTreeSet<String>,
    /// New dependencies (repo or AUR) that only the build or the tests need,
    /// not the installed result: they can go once the packages are built.
    pub build_only: Vec<String>,
    pub changes: Vec<Change>,
    pub notices: Vec<crate::pacman::Notice>,
}

impl AurPlan {
    pub fn is_empty(&self) -> bool {
        self.builds.is_empty()
    }
    pub fn step(&self) -> Step {
        Step {
            op: vec![AUR_OP.into()],
            targets: vec![],
            changes: self.changes.clone(),
            notices: self.notices.clone(),
        }
    }
    pub fn builds_package(&self, name: &str) -> bool {
        self.builds.iter().any(|b| b.pkgs.iter().any(|p| p == name))
    }
}

/// Split install targets into repo ones and AUR ones: a target that is not
/// in the sync repos (nor a group or `repo/name`) but is in the AUR.
pub fn split_targets(targets: &[String]) -> Result<(Vec<String>, Vec<String>)> {
    let sync = crate::pacman::sync_versions();
    let candidates: Vec<String> = targets
        .iter()
        .filter(|t| !t.contains('/') && !t.starts_with('-') && !sync.contains_key(t.as_str()))
        .filter(|t| crate::pacman::group_members(std::slice::from_ref(t)).is_empty())
        .cloned()
        .collect();
    if candidates.is_empty() {
        return Ok((targets.to_vec(), vec![]));
    }
    let found = info(&candidates)?;
    Ok(targets
        .iter()
        .cloned()
        .partition(|t| !found.contains_key(t.as_str())))
}

/// Resolve `targets` (AUR package names) and everything they need.
/// `versions` overrides the version shown (`latest-commit` for -git updates).
pub fn resolve(
    targets: &[String],
    versions: &HashMap<String, String>,
    needed: bool,
) -> Result<AurPlan> {
    let installed = crate::pacman::installed_versions()?;
    let mut pkgs: BTreeMap<String, Pkg> = BTreeMap::new();
    for (name, p) in info(targets)? {
        pkgs.insert(name, p);
    }
    for t in targets {
        if !pkgs.contains_key(t) {
            bail!("{t} is not in the AUR");
        }
    }
    // --needed: skip what is installed at the AUR version already.
    if needed {
        pkgs.retain(|n, p| {
            installed
                .get(n)
                .is_none_or(|v| vercmp(&p.version, v) != Ordering::Equal)
        });
    }
    let mut plan = AurPlan {
        explicit: pkgs.keys().cloned().collect(),
        ..AurPlan::default()
    };
    let mut edges: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut queue: Vec<String> = pkgs.keys().cloned().collect();
    let mut seen: HashSet<String> = queue.iter().cloned().collect();
    // New dependencies by what needs them: the installed result (runtime)
    // or only the build and its tests.
    let mut runtime_deps: BTreeSet<String> = BTreeSet::new();
    let mut build_deps: BTreeSet<String> = BTreeSet::new();
    // `check = no` in pala.conf: no tests, so no test-only dependencies.
    let with_check = settings().check;

    while let Some(name) = queue.pop() {
        let p = pkgs[&name].clone();
        let mut all: Vec<String> = p.depends.iter().chain(&p.make_depends).cloned().collect();
        if with_check {
            all.extend(p.check_depends.iter().cloned());
        }
        for dep in unsatisfied(&all)? {
            let dn = dep_name(&dep).to_string();
            let runtime = p.depends.iter().any(|d| d == &dep);
            // Built in this plan already (by name or provides)?
            if let Some(other) = pkgs
                .values()
                .find(|o| o.name == dn || o.provides.iter().any(|pr| dep_name(pr) == dn))
            {
                if other.name != name {
                    edges
                        .entry(name.clone())
                        .or_default()
                        .insert(other.name.clone());
                }
                continue;
            }
            if let Some(rp) = repo_provider(&dep) {
                if !installed.contains_key(&rp) {
                    if runtime {
                        runtime_deps.insert(rp.clone());
                    } else {
                        build_deps.insert(rp.clone());
                    }
                }
                let list = if installed.contains_key(&rp) {
                    &mut plan.with
                } else {
                    &mut plan.repo_deps
                };
                if !list.contains(&rp) {
                    list.push(rp);
                }
                continue;
            }
            let Some(found) = provider(&dn)? else {
                bail!("{name} needs {dep}, which is in neither the repos nor the AUR");
            };
            edges
                .entry(name.clone())
                .or_default()
                .insert(found.name.clone());
            if !installed.contains_key(&found.name) {
                if runtime {
                    runtime_deps.insert(found.name.clone());
                } else {
                    build_deps.insert(found.name.clone());
                }
            }
            if seen.insert(found.name.clone()) {
                queue.push(found.name.clone());
                pkgs.insert(found.name.clone(), found);
            }
        }
    }

    plan.builds = build_order(&pkgs, &edges)?;
    plan.build_only = build_deps
        .difference(&runtime_deps)
        .filter(|n| !plan.explicit.contains(*n))
        .cloned()
        .collect();
    for p in pkgs.values() {
        let old = installed.get(&p.name).cloned();
        let new = versions.get(&p.name).cloned().unwrap_or(p.version.clone());
        let action = match &old {
            None => Action::Install,
            Some(_) if new == LATEST_COMMIT => Action::Upgrade,
            Some(o) => match vercmp(&new, o) {
                Ordering::Greater => Action::Upgrade,
                Ordering::Less => Action::Downgrade,
                Ordering::Equal => Action::Reinstall,
            },
        };
        plan.changes.push(Change {
            name: p.name.clone(),
            action,
            old_version: old,
            new_version: Some(new),
            repo: "aur".into(),
            dl_size: 0,
            url: None,
            cached: false,
            isize_old: 0,
            isize_new: 0,
        });
        if p.out_of_date.is_some() {
            plan.notices.push(crate::pacman::Notice::Other(format!(
                "{} is flagged out of date on the AUR",
                p.name
            )));
        }
        if p.maintainer.is_none() {
            plan.notices.push(crate::pacman::Notice::Other(format!(
                "{} is orphaned on the AUR (no maintainer)",
                p.name
            )));
        }
    }
    Ok(plan)
}

/// Group packages by PKGBUILD (pkgbase) and order the builds so that every
/// AUR dependency is built (and installed) before what needs it.
fn build_order(
    pkgs: &BTreeMap<String, Pkg>,
    edges: &BTreeMap<String, BTreeSet<String>>,
) -> Result<Vec<Build>> {
    let base_of = |n: &str| match pkgs.get(n) {
        Some(p) if !p.package_base.is_empty() => p.package_base.clone(),
        _ => n.to_string(),
    };
    let mut builds: BTreeMap<String, Build> = BTreeMap::new();
    for p in pkgs.values() {
        let b = builds.entry(base_of(&p.name)).or_insert_with(|| Build {
            base: base_of(&p.name),
            pkgs: vec![],
            version: p.version.clone(),
            needed_by_later: false,
            needs: vec![],
        });
        b.pkgs.push(p.name.clone());
    }
    // base -> bases it needs
    let mut needs: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (from, tos) in edges {
        for to in tos {
            let (a, b) = (base_of(from), base_of(to));
            if a != b {
                needs.entry(a).or_default().insert(b.clone());
                if let Some(dep) = builds.get_mut(&b) {
                    dep.needed_by_later = true;
                }
            }
        }
    }
    for (base, deps) in &needs {
        if let Some(b) = builds.get_mut(base) {
            b.needs = deps.iter().cloned().collect();
        }
    }
    let mut order = Vec::new();
    let mut done: BTreeSet<String> = BTreeSet::new();
    while done.len() < builds.len() {
        let ready: Vec<String> = builds
            .keys()
            .filter(|b| !done.contains(*b))
            .filter(|b| {
                needs
                    .get(*b)
                    .is_none_or(|n| n.iter().all(|d| done.contains(d)))
            })
            .cloned()
            .collect();
        if ready.is_empty() {
            let left: Vec<&String> = builds.keys().filter(|b| !done.contains(*b)).collect();
            bail!("AUR packages depend on each other in a circle: {left:?}");
        }
        for b in ready {
            order.push(builds[&b].clone());
            done.insert(b);
        }
    }
    Ok(order)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_update_lists() {
        let text = "audit 4.2.1-1 -> 4.2.2-1\nspotify 1:1.2-1 -> 1:1.2-1 [ignored]\ngarbage\n";
        let u = parse_updates(text);
        assert_eq!(u.len(), 1);
        assert_eq!(u[0].0, "audit");
    }

    #[test]
    fn reads_rpc_replies() {
        let body = r#"{"resultcount":1,"type":"multiinfo","version":5,"results":[
            {"Name":"lib32-audit","PackageBase":"lib32-audit","Version":"4.2.2-1",
             "Depends":["audit=4.2.2","lib32-glibc"],"MakeDepends":["lib32-gcc-libs"],
             "OutOfDate":1764000000,"Maintainer":null,"NumVotes":12}]}"#;
        let r: Reply = serde_json::from_str(body).unwrap();
        let p = &r.results[0];
        assert_eq!(p.package_base, "lib32-audit");
        assert_eq!(p.depends[0], "audit=4.2.2");
        assert_eq!(p.make_depends, vec!["lib32-gcc-libs"]);
        assert!(p.check_depends.is_empty());
        assert_eq!(p.out_of_date, Some(1764000000));
        assert_eq!(p.maintainer, None);
    }

    #[test]
    fn finds_git_sources() {
        let s = "pkgbase = freerdp-git\n\
                 \tsource = freerdp::git+https://github.com/FreeRDP/FreeRDP.git\n\
                 \tsource = x::git+https://e.org/x.git#branch=dev\n\
                 \tsource = y::git+https://e.org/y.git#tag=v1?signed\n\
                 \tsource = https://e.org/file.tar.gz\n\
                 \tsource_x86_64 = git+https://e.org/z.git?signed\n";
        assert_eq!(
            git_sources(s),
            vec![
                (
                    "https://github.com/FreeRDP/FreeRDP.git".into(),
                    "HEAD".into()
                ),
                ("https://e.org/x.git".into(), "dev".into()),
                ("https://e.org/z.git".into(), "HEAD".into()),
            ]
        );
    }

    #[test]
    fn reads_commit_from_version() {
        assert_eq!(version_commit("3.34.1.r335.g67f8327-1"), Some("67f8327"));
        assert_eq!(version_commit("r843.ea6b9f1-1.1"), None);
        assert_eq!(version_commit("1.2.3-1"), None);
    }

    #[test]
    fn recognizes_qua() {
        let v = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
        assert_eq!(qua_args(&v("-Qua")), Some(false));
        assert_eq!(qua_args(&v("-Qau")), Some(false));
        assert_eq!(qua_args(&v("-Quaq")), Some(true));
        assert_eq!(qua_args(&v("-Qu -a")), Some(false));
        assert_eq!(qua_args(&v("--query --upgrades --aur --quiet")), Some(true));
        assert_eq!(qua_args(&v("-Qu")), None);
        assert_eq!(qua_args(&v("-Qua foo")), None);
        assert_eq!(qua_args(&v("-Qia")), None);
        assert_eq!(qua_args(&v("-Sua")), None);
    }

    #[test]
    fn dependency_names() {
        assert_eq!(dep_name("audit=4.2.2"), "audit");
        assert_eq!(dep_name("qt6-base>=6.9"), "qt6-base");
        assert_eq!(dep_name("libfoo.so"), "libfoo.so");
    }

    fn pkg(name: &str, base: &str) -> Pkg {
        Pkg {
            name: name.into(),
            package_base: base.into(),
            version: "1-1".into(),
            ..Pkg::default()
        }
    }

    #[test]
    fn orders_builds_dependencies_first() {
        let pkgs: BTreeMap<String, Pkg> = [
            pkg("app", "app"),
            pkg("libx", "libx-split"),
            pkg("libx-extra", "libx-split"),
            pkg("tool", "tool"),
        ]
        .into_iter()
        .map(|p| (p.name.clone(), p))
        .collect();
        let set = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>();
        let edges: BTreeMap<String, BTreeSet<String>> = [
            ("app".to_string(), set(&["libx", "tool"])),
            ("libx-extra".to_string(), set(&["libx"])),
            ("tool".to_string(), set(&["libx-extra"])),
        ]
        .into_iter()
        .collect();
        let order = build_order(&pkgs, &edges).unwrap();
        let bases: Vec<&str> = order.iter().map(|b| b.base.as_str()).collect();
        assert_eq!(bases, vec!["libx-split", "tool", "app"]);
        assert_eq!(order[0].pkgs, vec!["libx", "libx-extra"]);
        assert!(order[0].needed_by_later && order[1].needed_by_later);
        assert!(!order[2].needed_by_later);
        assert_eq!(order[2].needs, vec!["libx-split", "tool"]);

        let circle: BTreeMap<String, BTreeSet<String>> = [
            ("app".to_string(), set(&["tool"])),
            ("tool".to_string(), set(&["app"])),
        ]
        .into_iter()
        .collect();
        assert!(build_order(&pkgs, &circle).is_err());
    }

    #[test]
    fn encodes_names_for_urls() {
        assert_eq!(encode("libc++"), "libc%2B%2B");
        assert_eq!(encode("lib32-audit"), "lib32-audit");
    }
}
