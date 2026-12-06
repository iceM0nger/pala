//! `pala -Ss`: search the sync repos and the AUR together, each result
//! labelled with where it comes from.
use crate::theme::theme;
use anyhow::Result;
use console::style;
use std::collections::HashMap;
use std::process::Stdio;

#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub repo: String,
    pub name: String,
    pub version: String,
    pub description: String,
    /// `[installed]` or `[installed: 1.2-1]` as pacman prints it.
    pub installed: Option<String>,
    /// AUR only: votes and popularity.
    pub votes: Option<(u64, f64)>,
    pub out_of_date: bool,
}

/// `-Ss`, `-Ssq`, `-Sqs` with search terms and no other options:
/// (terms, quiet). Anything else goes straight to pacman.
pub fn args(raw: &[String]) -> Option<(Vec<String>, bool)> {
    let (op, rest) = raw.split_first()?;
    let flags = op.strip_prefix("-S")?;
    if op.starts_with("--") || !flags.contains('s') || !flags.chars().all(|c| c == 's' || c == 'q')
    {
        return None;
    }
    if rest.is_empty() || rest.iter().any(|a| a.starts_with('-')) {
        return None;
    }
    Some((rest.to_vec(), flags.contains('q')))
}

/// pacman -Ss output: `repo/name version (groups) [installed]` + description.
pub fn parse_pacman(out: &str) -> Vec<Hit> {
    let mut hits: Vec<Hit> = Vec::new();
    for line in out.lines() {
        if let Some(desc) = line.strip_prefix("    ") {
            if let Some(h) = hits.last_mut() {
                h.description = desc.trim().to_string();
            }
            continue;
        }
        let mut f = line.split_whitespace();
        let (Some(id), Some(version)) = (f.next(), f.next()) else {
            continue;
        };
        let Some((repo, name)) = id.split_once('/') else {
            continue;
        };
        let installed = line
            .find(" [installed")
            .map(|i| line[i + 1..].trim().to_string());
        hits.push(Hit {
            repo: repo.into(),
            name: name.into(),
            version: version.into(),
            description: String::new(),
            installed,
            votes: None,
            out_of_date: false,
        });
    }
    hits
}

fn repo_hits(terms: &[String]) -> Vec<Hit> {
    let out = crate::pacman::command()
        .arg("-Ss")
        .arg("--")
        .args(terms)
        .env("LC_ALL", "C")
        .stderr(Stdio::null())
        .output();
    out.map(|o| parse_pacman(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default()
}

/// The AUR searches one word: use the longest, then keep the results that
/// match every term (name or description, case ignored).
fn aur_hits(terms: &[String]) -> Result<Vec<Hit>> {
    let Some(word) = terms.iter().max_by_key(|t| t.len()) else {
        return Ok(vec![]);
    };
    let terms: Vec<String> = terms.iter().map(|t| t.to_lowercase()).collect();
    let installed = crate::pacman::installed_versions().unwrap_or_default();
    let mut hits: Vec<Hit> = crate::aur::search(word)?
        .into_iter()
        .filter(|p| {
            let text = format!(
                "{} {}",
                p.name.to_lowercase(),
                p.description.clone().unwrap_or_default().to_lowercase()
            );
            terms.iter().all(|t| text.contains(t.as_str()))
        })
        .map(|p| Hit {
            installed: installed.get(&p.name).map(|v| {
                if *v == p.version {
                    "[installed]".to_string()
                } else {
                    format!("[installed: {v}]")
                }
            }),
            repo: "aur".into(),
            votes: Some((p.num_votes, p.popularity)),
            out_of_date: p.out_of_date.is_some(),
            name: p.name,
            version: p.version,
            description: p.description.unwrap_or_default(),
        })
        .collect();
    // Most popular first, like the AUR web page.
    hits.sort_by(|a, b| {
        let pop = |h: &Hit| h.votes.map_or(0.0, |v| v.1);
        pop(b).total_cmp(&pop(a))
    });
    Ok(hits)
}

fn print_hit(h: &Hit) {
    let th = theme();
    let mut line = format!(
        "{}{}{} {}",
        th.repo.paint(&h.repo, true),
        style("/").dim(),
        th.name.paint(&h.name, true),
        th.new_version.paint(&h.version, false),
    );
    if let Some((votes, pop)) = h.votes {
        line.push_str(&format!(" {}", style(format!("(+{votes} {pop:.2})")).dim()));
    }
    if h.out_of_date {
        line.push_str(&format!(" {}", style("[out of date]").red()));
    }
    if let Some(i) = &h.installed {
        line.push_str(&format!(" {}", style(i).cyan().bold()));
    }
    println!("{line}");
    if !h.description.is_empty() {
        println!("    {}", h.description);
    }
}

pub fn run(terms: &[String], quiet: bool) -> Result<()> {
    let repo = repo_hits(terms);
    let aur = if crate::aur::enabled() {
        let sp = (!quiet).then(|| crate::ui::spinner("Searching the AUR..."));
        let r = aur_hits(terms);
        if let Some(sp) = sp {
            sp.finish_and_clear();
        }
        match r {
            Ok(h) => h,
            Err(e) => {
                crate::ui::warn(format!("{e:#}"));
                vec![]
            }
        }
    } else {
        vec![]
    };
    if quiet {
        for h in repo.iter().chain(&aur) {
            println!("{}", h.name);
        }
    } else {
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for h in repo.iter().chain(&aur) {
            print_hit(h);
            *counts.entry(&h.repo).or_default() += 1;
        }
        if !repo.is_empty() || !aur.is_empty() {
            println!(
                "\n{} {} in the repos {} {} in the AUR",
                style("::").blue().bold(),
                style(repo.len()).bold(),
                style("·").dim(),
                style(aur.len()).bold()
            );
        }
    }
    if repo.is_empty() && aur.is_empty() {
        std::process::exit(1);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn recognizes_search_args() {
        assert_eq!(args(&v("-Ss neovim")), Some((v("neovim"), false)));
        assert_eq!(args(&v("-Ssq neo vim")), Some((v("neo vim"), true)));
        assert_eq!(args(&v("-Si neovim")), None);
        assert_eq!(args(&v("-Ss")), None);
        assert_eq!(args(&v("-Ss neovim --color always")), None);
        assert_eq!(args(&v("-Syu")), None);
    }

    #[test]
    fn parses_pacman_search() {
        let out = "extra/neovim 0.11.5-1 [installed]\n    Fork of Vim\n\
                   core/base-devel 1-2 (base-devel) [installed: 1-1]\n    Basic tools\n\
                   extra/neovim-qt 0.2.19-1\n    Qt GUI\n";
        let h = parse_pacman(out);
        assert_eq!(h.len(), 3);
        assert_eq!(h[0].repo, "extra");
        assert_eq!(h[0].installed.as_deref(), Some("[installed]"));
        assert_eq!(h[1].installed.as_deref(), Some("[installed: 1-1]"));
        assert_eq!(h[2].description, "Qt GUI");
        assert_eq!(h[2].installed, None);
    }
}
