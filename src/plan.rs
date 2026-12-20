//! Turning a pacman operation into a list of changes, before running it.
use crate::conf::PacConf;
use crate::pacman::{self, PRINT_FORMAT};
use crate::vercmp::vercmp;
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Install,
    Reinstall,
    Upgrade,
    Downgrade,
    Remove,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Change {
    pub name: String,
    pub action: Action,
    pub old_version: Option<String>,
    pub new_version: Option<String>,
    pub repo: String,
    /// Package size as pacman reports it (download size for repo packages).
    #[serde(skip)]
    pub dl_size: u64,
    #[serde(skip)]
    pub url: Option<String>,
    /// Already in the cache, nothing to download.
    #[serde(skip)]
    pub cached: bool,
    #[serde(skip)]
    pub isize_old: u64,
    #[serde(skip)]
    pub isize_new: u64,
}

impl Change {
    pub fn filename(&self) -> Option<&str> {
        self.url.as_deref().and_then(|u| u.rsplit('/').next())
    }
    pub fn needs_download(&self) -> bool {
        self.url.is_some() && !self.cached
    }
}

/// One pacman invocation: `pacman <op...> -- <targets...>`.
#[derive(Debug, Clone)]
pub struct Step {
    pub op: Vec<String>,
    pub targets: Vec<String>,
    pub changes: Vec<Change>,
    /// pacman warnings from planning: packages kept or held back, etc.
    pub notices: Vec<pacman::Notice>,
}

impl Step {
    pub fn is_remove(&self) -> bool {
        self.op.first().is_some_and(|o| o.starts_with("-R"))
    }
}

/// The op for `--print`: pacman refuses `--nosave` (`-Rn`) there, and it
/// does not change what gets removed, only whether config files are kept.
pub fn print_op(op: &[String]) -> Vec<String> {
    op.iter()
        .filter(|a| *a != "--nosave")
        .map(|a| {
            if a.starts_with("-R") {
                a.replace('n', "")
            } else {
                a.clone()
            }
        })
        .collect()
}

pub fn plan_step(conf: &PacConf, op: Vec<String>, targets: Vec<String>) -> Result<Step> {
    let mut args = print_op(&op);
    args.extend(["--noconfirm", "--print", "--print-format", PRINT_FORMAT].map(String::from));
    args.push("--".into());
    args.extend(targets.iter().cloned());
    let (out, warnings) = pacman::run(&args)?;
    let printed = pacman::parse_print(&out);
    let notices = warnings
        .iter()
        .map(|w| pacman::parse_warning(w))
        // Already visible as a Reinstalling row.
        .filter(|n| !matches!(n, pacman::Notice::UpToDate { skipped: false, .. }))
        .collect();

    let mut step = Step {
        op,
        targets,
        changes: Vec::new(),
        notices,
    };
    let removing = step.is_remove();
    let local = pacman::installed_versions()?;

    for t in printed {
        let old = local.get(&t.name).cloned();
        let (action, old_version, new_version) = if removing {
            (Action::Remove, Some(t.version.clone()), None)
        } else {
            let action = match &old {
                None => Action::Install,
                Some(o) => match vercmp(&t.version, o) {
                    Ordering::Equal => Action::Reinstall,
                    Ordering::Greater => Action::Upgrade,
                    Ordering::Less => Action::Downgrade,
                },
            };
            (action, old, Some(t.version.clone()))
        };
        let remote = !removing && pacman::is_remote(&t.location);
        let url = remote.then(|| t.location.clone());
        let cached = url
            .as_deref()
            .and_then(|u| u.rsplit('/').next())
            .is_some_and(|f| conf.cached(f).is_some());
        step.changes.push(Change {
            name: t.name,
            action,
            old_version,
            new_version,
            repo: if removing {
                "local".into()
            } else if t.repo.is_empty() {
                "file".into()
            } else {
                t.repo
            },
            dl_size: if removing { 0 } else { t.size },
            url,
            cached,
            isize_old: 0,
            isize_new: 0,
        });
    }
    fill_sizes(&mut step);
    // pacman hides its own warnings in --print mode, so work them out here.
    for n in derived_notices(conf, &step, &local) {
        if !step
            .notices
            .iter()
            .any(|m| notice_name(m) == notice_name(&n))
        {
            step.notices.push(n);
        }
    }
    Ok(step)
}

fn notice_name(n: &pacman::Notice) -> Option<&str> {
    match n {
        pacman::Notice::Newer { name, .. }
        | pacman::Notice::Ignored { name, .. }
        | pacman::Notice::UpToDate { name, .. }
        | pacman::Notice::Blocked { name, .. }
        | pacman::Notice::Waiting { name, .. } => Some(name),
        pacman::Notice::Other(_) => None,
    }
}

/// Values given to `--ignore` / `--ignoregroup` on the command line.
pub fn cli_values(op: &[String], key: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut it = op.iter();
    while let Some(a) = it.next() {
        let v = if a == key {
            it.next().cloned()
        } else {
            a.strip_prefix(&format!("{key}=")).map(str::to_string)
        };
        if let Some(v) = v {
            out.extend(v.split(',').filter(|s| !s.is_empty()).map(str::to_string));
        }
    }
    out
}

/// Warning (installed newer than the repo), Held back (IgnorePkg/IgnoreGroup)
/// and Skipped (--needed, already up to date), computed from -Sl.
fn derived_notices(
    conf: &PacConf,
    step: &Step,
    local: &std::collections::HashMap<String, String>,
) -> Vec<pacman::Notice> {
    let Some(op) = step.op.first().filter(|o| o.starts_with("-S")) else {
        return Vec::new();
    };
    let upgrades = op.matches('u').count();
    let needed = step.op.iter().any(|o| o == "--needed");
    if upgrades == 0 && !needed {
        return Vec::new();
    }
    let sync = pacman::sync_versions();
    let planned: std::collections::HashSet<&str> =
        step.changes.iter().map(|c| c.name.as_str()).collect();
    let mut out = Vec::new();

    if upgrades > 0 {
        let mut ignore = conf.ignore_pkg.clone();
        ignore.extend(cli_values(&step.op, "--ignore"));
        let mut groups = conf.ignore_group.clone();
        groups.extend(cli_values(&step.op, "--ignoregroup"));
        let in_groups = pacman::group_members(&groups);
        let ignored = |name: &str| {
            ignore.iter().any(|p| pacman::glob_match(p, name))
                || in_groups.iter().any(|g| g == name)
        };
        for (name, lv) in local {
            if planned.contains(name.as_str()) {
                continue;
            }
            let Some((repo, sv)) = sync.get(name) else {
                continue;
            };
            match vercmp(lv, sv) {
                // -Suu would plan it as a downgrade instead.
                Ordering::Greater if upgrades < 2 => out.push(pacman::Notice::Newer {
                    name: name.clone(),
                    local: lv.clone(),
                    repo: repo.clone(),
                    repo_version: sv.clone(),
                }),
                Ordering::Less if ignored(name) => out.push(pacman::Notice::Ignored {
                    name: name.clone(),
                    old: lv.clone(),
                    new: sv.clone(),
                }),
                _ => {}
            }
        }
    }
    if needed {
        for t in &step.targets {
            let name = t.rsplit('/').next().unwrap_or(t);
            if planned.contains(name) {
                continue;
            }
            if let (Some(lv), Some((_, sv))) = (local.get(name), sync.get(name))
                && lv == sv
            {
                out.push(pacman::Notice::UpToDate {
                    name: name.to_string(),
                    version: lv.clone(),
                    skipped: true,
                });
            }
        }
    }
    out.sort_by(|a, b| notice_name(a).cmp(&notice_name(b)));
    out
}

fn fill_sizes(step: &mut Step) {
    // Sizes of what is installed now.
    let installed: Vec<String> = step
        .changes
        .iter()
        .filter(|c| c.old_version.is_some())
        .map(|c| c.name.clone())
        .collect();
    let old = if installed.is_empty() {
        Default::default()
    } else {
        pacman::installed_sizes([vec!["-Qi".into(), "--".into()], installed].concat())
    };

    // Sizes of what will be installed.
    let mut new = std::collections::HashMap::new();
    if !step.is_remove() {
        let sync: Vec<String> = step
            .changes
            .iter()
            .filter(|c| c.repo != "file")
            .map(|c| format!("{}/{}", c.repo, c.name))
            .collect();
        if !sync.is_empty() {
            new.extend(pacman::installed_sizes(
                [vec!["-Si".into(), "--".into()], sync].concat(),
            ));
        }
        if step.op.first().is_some_and(|o| o.starts_with("-U")) && !step.targets.is_empty() {
            let files = [vec!["-Qip".into(), "--".into()], step.targets.clone()].concat();
            new.extend(pacman::installed_sizes(files));
        }
    }

    for c in &mut step.changes {
        c.isize_old = old.get(&c.name).copied().unwrap_or(0);
        c.isize_new = new.get(&c.name).copied().unwrap_or(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn print_op_drops_nosave() {
        let v = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
        assert_eq!(print_op(&v("-Rns")), v("-Rs"));
        assert_eq!(print_op(&v("-R --nosave --recursive")), v("-R --recursive"));
        assert_eq!(print_op(&v("-Rn")), v("-R"));
        assert_eq!(print_op(&v("-S --needed")), v("-S --needed"));
    }
}
