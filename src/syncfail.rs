//! Why a database sync failed, and what to do about it.
use console::style;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// The repo a sync error is about: `core: signature from "X" is invalid`,
/// `failed to update core (reason)`, `database 'core' is not valid (reason)`.
pub fn failed_repo<'a>(error: &str, repos: &'a [String]) -> Option<&'a str> {
    let name = if let Some(r) = error.strip_prefix("failed to update ") {
        r.split_whitespace().next()?
    } else if let Some(r) = error.strip_prefix("database '") {
        r.split('\'').next()?
    } else {
        error.split_once(": ")?.0
    };
    repos.iter().find(|r| *r == name).map(String::as_str)
}

/// `failed retrieving file 'core.db' from host : reason` as (repo, host).
/// Not final: pacman goes on with the repo's next mirror.
pub fn failed_download(error: &str) -> Option<(&str, &str)> {
    let r = error.strip_prefix("failed retrieving file '")?;
    let (file, r) = r.split_once("' from ")?;
    let file = file.strip_suffix(".sig").unwrap_or(file);
    let repo = file
        .strip_suffix(".db")
        .or_else(|| file.strip_suffix(".files"))?;
    Some((repo, r.split_whitespace().next()?))
}

pub fn host(url: &str) -> Option<&str> {
    let h = url.split_once("://")?.1.split(['/', ':']).next()?;
    (!h.is_empty()).then_some(h)
}

fn invalid_signature(error: &str) -> bool {
    error.contains(": signature from ") && error.ends_with(" is invalid")
}

/// The times of a database and its signature when they are too far apart to
/// be one upload. pacman keeps the mirror's own times on both files.
fn half_updated(dir: &Path, repo: &str) -> Option<(SystemTime, SystemTime)> {
    let time = |f: String| std::fs::metadata(dir.join(f)).ok()?.modified().ok();
    let db = time(format!("{repo}.db"))?;
    let sig = time(format!("{repo}.db.sig"))?;
    let gap = sig
        .duration_since(db)
        .or_else(|_| db.duration_since(sig))
        .ok()?;
    (gap > Duration::from_secs(60)).then_some((db, sig))
}

/// The file and line number of the `Server =` line that gives `server`
/// (a URL as pacman-conf prints it, variables filled in).
fn server_line(files: &[PathBuf], server: &str, repo: &str) -> Option<(PathBuf, usize)> {
    let server = server.trim_end_matches('/');
    let mut best: Option<(usize, PathBuf, usize)> = None;
    for f in files {
        let Ok(text) = std::fs::read_to_string(f) else {
            continue;
        };
        for (i, l) in text.lines().enumerate() {
            let Some((key, url)) = l.split_once('=') else {
                continue;
            };
            if key.trim() != "Server" {
                continue;
            }
            let url = url.trim().trim_end_matches('/').replace("$repo", repo);
            // The length $arch stands for; the shortest is the right line,
            // as `$arch` alone would also fit what `$arch_v4` gives.
            let arch = match url.split_once("$arch") {
                None if url == server => 0,
                Some((a, b)) if server.len() > a.len() + b.len() => {
                    if !server.starts_with(a) || !server.ends_with(b) {
                        continue;
                    }
                    server.len() - a.len() - b.len()
                }
                _ => continue,
            };
            if best.as_ref().is_none_or(|(n, ..)| arch < *n) {
                best = Some((arch, f.clone(), i + 1));
            }
        }
    }
    best.map(|(_, f, n)| (f, n))
}

/// pacman.conf and the files in the pacman.d next to it.
fn conf_files() -> Vec<PathBuf> {
    let conf = crate::repo::conf_path();
    let dir = conf.with_file_name("pacman.d");
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    files.sort();
    files.insert(0, conf);
    files
}

/// Explain databases whose signature did not match: nearly always a mirror
/// caught in the middle of an update, not a problem with the user's keys.
pub fn explain(errors: &[String], repos: &[String], sync_dir: &Path) {
    let mut bad: Vec<&str> = errors
        .iter()
        .filter(|e| invalid_signature(e))
        .filter_map(|e| failed_repo(e, repos))
        .collect();
    bad.dedup();
    if bad.is_empty() {
        return;
    }
    let servers = crate::conf::PacConf::servers(bad.iter().map(|r| r.to_string()));
    let files = conf_files();
    let clock = |t: SystemTime| {
        chrono::DateTime::<chrono::Local>::from(t)
            .format("%b %-d %H:%M")
            .to_string()
    };
    let say = |text: String| {
        for l in crate::ui::wrap(&text, crate::ui::width().saturating_sub(4)) {
            println!("   {l}");
        }
    };
    let mut shown: Vec<PathBuf> = Vec::new();
    println!();
    for repo in bad {
        // Mirrors that failed to answer were skipped; the next one answered.
        let down: Vec<&str> = errors
            .iter()
            .filter_map(|e| failed_download(e))
            .filter(|(r, _)| *r == repo)
            .map(|(_, h)| h)
            .collect();
        let list = servers.get(repo).map(Vec::as_slice).unwrap_or_default();
        let mut up = list
            .iter()
            .filter(|s| host(s).is_some_and(|h| !down.contains(&h)));
        let used = up.next();
        let mirror = used.and_then(|s| host(s)).unwrap_or("the mirror");
        println!("{} {repo}", style("Why:").yellow().bold());
        match half_updated(sync_dir, repo) {
            Some((db, sig)) => say(format!(
                "{mirror} looks half updated: its database is from {}, the signature from {}.",
                clock(db),
                clock(sig)
            )),
            None => say(format!(
                "The database and signature from {mirror} do not match; it is probably being updated."
            )),
        }
        let Some(next) = up.next().and_then(|s| host(s)) else {
            continue;
        };
        let Some((file, line)) = used.and_then(|s| server_line(&files, s, repo)) else {
            continue;
        };
        if shown.contains(&file) {
            continue;
        }
        say(format!(
            "To use {next} instead, put # in front of line {line}:"
        ));
        // On its own line, never wrapped, so it can be copied.
        println!("   sudo nvim +{line} {}", file.display());
        shown.push(file);
    }
    say("Or wait a while and run the update again.".into());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_failed_repo() {
        let repos = ["cachyos-znver4".to_string(), "core".to_string()];
        let e = r#"cachyos-znver4: signature from "CachyOS <admin@cachyos.org>" is invalid"#;
        assert_eq!(failed_repo(e, &repos), Some("cachyos-znver4"));
        assert!(invalid_signature(e));
        assert_eq!(
            failed_repo("failed to update core (invalid url)", &repos),
            Some("core")
        );
        assert_eq!(
            failed_repo("database 'core' is not valid (bad)", &repos),
            Some("core")
        );
        let all = "failed to synchronize all databases (unexpected error)";
        assert_eq!(failed_repo(all, &repos), None);
        assert!(!invalid_signature(
            r#"core: signature from "X" is unknown trust"#
        ));
    }

    #[test]
    fn reads_download_errors() {
        let e = "failed retrieving file 'core.db' from a.example : Connection timed out";
        assert_eq!(failed_download(e), Some(("core", "a.example")));
        let e = "failed retrieving file 'x.db.sig' from b.example : 404";
        assert_eq!(failed_download(e), Some(("x", "b.example")));
        assert_eq!(failed_download("core: bad"), None);
        assert_eq!(host("https://a.example/repo/x"), Some("a.example"));
    }

    #[test]
    fn finds_the_mirror_line_and_mixed_times() {
        let dir = std::env::temp_dir().join(format!("pala-syncfail-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (v1, v4) = (dir.join("mirrorlist"), dir.join("v4-mirrorlist"));
        std::fs::write(&v1, "Server = https://a.example/repo/$arch/$repo\n").unwrap();
        std::fs::write(
            &v4,
            "# Server = https://a.example/repo/$arch_v4/$repo\n\nServer = https://a.example/repo/$arch_v4/$repo\n",
        )
        .unwrap();
        let files = [v1.clone(), v4.clone()];
        assert_eq!(
            server_line(&files, "https://a.example/repo/x86_64_v4/z", "z"),
            Some((v4, 3))
        );
        assert_eq!(
            server_line(&files, "https://a.example/repo/x86_64/z", "z"),
            Some((v1, 1))
        );
        assert_eq!(server_line(&files, "https://b.example/z", "z"), None);

        let db = std::fs::File::create(dir.join("z.db")).unwrap();
        let sig = std::fs::File::create(dir.join("z.db.sig")).unwrap();
        let now = SystemTime::now();
        db.set_modified(now).unwrap();
        sig.set_modified(now + Duration::from_secs(1)).unwrap();
        assert!(half_updated(&dir, "z").is_none());
        db.set_modified(now - Duration::from_secs(3600)).unwrap();
        assert!(half_updated(&dir, "z").is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
