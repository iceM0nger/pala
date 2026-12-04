//! pacman-compatible command line: `pala -Syu`, `pala -S nvim`, `pala -Rns foo`.
//!
//! Transactions (-S with targets or -u, -R, -U) get the pala treatment.
//! Everything else (-Ss, -Si, -Q*, -Sc, -F, -D, -T...) goes straight to pacman.

#[derive(Debug, PartialEq)]
pub enum Mode {
    /// A transaction pala draws itself. `refresh` = number of `y` (1 = -Sy, 2 = -Syy).
    Transaction {
        refresh: usize,
        /// pacman op cluster without `y`, plus long options (e.g. `-Su --ignore linux`).
        op: Vec<String>,
        targets: Vec<String>,
        assume_yes: bool,
        dry_run: bool,
        /// Long options to also pass to the refresh (`--config`, `--dbpath`...).
        extra: Vec<String>,
    },
    /// Only `-Sy` / `-Syy`.
    Refresh { level: usize, extra: Vec<String> },
    /// Hand the arguments to pacman unchanged.
    Passthrough { args: Vec<String>, needs_root: bool },
}

const OPS: &str = "SRUQFDT";

/// Long pacman options that take a separate value.
const VALUE_OPTS: &[&str] = &[
    "overwrite",
    "ignore",
    "ignoregroup",
    "assume-installed",
    "dbpath",
    "root",
    "config",
    "cachedir",
    "arch",
    "gpgdir",
    "hookdir",
    "logfile",
    "print-format",
    "sysroot",
    "color",
];

/// Does this look like `pala -S...` rather than `pala install ...`?
pub fn is_pacman_style(args: &[String]) -> bool {
    let Some(first) = args.first() else {
        return false;
    };
    if let Some(long) = first.strip_prefix("--") {
        return matches!(
            long,
            "sync" | "remove" | "upgrade" | "query" | "files" | "database" | "deptest"
        );
    }
    first
        .strip_prefix('-')
        .and_then(|s| s.chars().next())
        .is_some_and(|c| OPS.contains(c))
}

pub fn parse(args: &[String]) -> Mode {
    let mut op: Option<char> = None;
    let mut mods = String::new();
    let mut long: Vec<String> = Vec::new();
    let mut targets: Vec<String> = Vec::new();
    let mut assume_yes = false;
    let mut dry_run = false;
    let mut passthrough: Vec<String> = Vec::new();

    let mut i = 0;
    let mut only_targets = false;
    while i < args.len() {
        let a = &args[i];
        i += 1;
        if only_targets {
            targets.push(a.clone());
            passthrough.push(a.clone());
            continue;
        }
        if a == "--dry-run" {
            dry_run = true;
            continue; // pala's own flag, pacman must not see it
        }
        passthrough.push(a.clone());
        if a == "--" {
            only_targets = true;
        } else if let Some(name) = a.strip_prefix("--") {
            let (key, has_value) = match name.split_once('=') {
                Some((k, _)) => (k, true),
                None => (name, false),
            };
            let letter = match key {
                "sync" => {
                    op = Some('S');
                    None
                }
                "remove" => {
                    op = Some('R');
                    None
                }
                "upgrade" => {
                    op = Some('U');
                    None
                }
                "query" => {
                    op = Some('Q');
                    None
                }
                "files" => {
                    op = Some('F');
                    None
                }
                "database" => {
                    op = Some('D');
                    None
                }
                "deptest" => {
                    op = Some('T');
                    None
                }
                "refresh" => Some('y'),
                "sysupgrade" | "unneeded" => Some('u'),
                "search" | "recursive" => Some('s'),
                "info" => Some('i'),
                "list" => Some('l'),
                "groups" => Some('g'),
                "clean" | "cascade" => Some('c'),
                "print" => Some('p'),
                "downloadonly" => Some('w'),
                "nosave" => Some('n'),
                "noconfirm" => {
                    assume_yes = true;
                    None
                }
                "confirm" => None,
                _ => {
                    long.push(a.clone());
                    if VALUE_OPTS.contains(&key) && !has_value && i < args.len() {
                        long.push(args[i].clone());
                        passthrough.push(args[i].clone());
                        i += 1;
                    }
                    None
                }
            };
            if let Some(c) = letter {
                mods.push(c);
            }
        } else if a.len() > 1 && a.starts_with('-') {
            for c in a[1..].chars() {
                match c {
                    c if OPS.contains(c) => op = Some(c),
                    // -b DBPATH / -r ROOT take a value
                    'b' | 'r' => {
                        long.push(format!("-{c}"));
                        if i < args.len() {
                            long.push(args[i].clone());
                            passthrough.push(args[i].clone());
                            i += 1;
                        }
                    }
                    c => mods.push(c),
                }
            }
        } else {
            targets.push(a.clone());
        }
    }

    let refresh = mods.matches('y').count();
    let rest: String = mods.chars().filter(|&c| c != 'y').collect();
    let pass = |needs_root: bool| Mode::Passthrough {
        args: passthrough.clone(),
        needs_root,
    };
    let tx = |letter: char| {
        let mut op = vec![format!("-{letter}{rest}")];
        op.extend(long.iter().cloned());
        Mode::Transaction {
            refresh,
            op,
            targets: targets.clone(),
            assume_yes,
            dry_run,
            extra: long.clone(),
        }
    };
    // -h on any op is pacman's own help.
    if rest.contains('h') {
        return pass(false);
    }

    match op {
        Some('S') => {
            if rest.chars().any(|c| "silgcpw".contains(c)) {
                // query / clean / download-only; root only if it writes something
                pass(refresh > 0 || rest.contains('c') || rest.contains('w'))
            } else if !rest.contains('u') && targets.is_empty() {
                if refresh > 0 {
                    Mode::Refresh {
                        level: refresh,
                        extra: long.clone(),
                    }
                } else {
                    pass(false)
                }
            } else {
                tx('S')
            }
        }
        Some(l @ ('R' | 'U')) => {
            if rest.contains('p') || targets.is_empty() {
                pass(false)
            } else {
                tx(l)
            }
        }
        Some('D') => pass(!rest.contains('k')),
        Some('F') => pass(refresh > 0),
        _ => pass(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Mode {
        parse(&s.split_whitespace().map(String::from).collect::<Vec<_>>())
    }
    fn v(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn detects_style() {
        assert!(is_pacman_style(&v("-Syu")));
        assert!(is_pacman_style(&v("--sync foo")));
        assert!(!is_pacman_style(&v("install foo")));
        assert!(!is_pacman_style(&v("-h")));
        assert!(!is_pacman_style(&v("--version")));
    }

    #[test]
    fn transactions() {
        assert_eq!(
            p("-Syu"),
            Mode::Transaction {
                refresh: 1,
                op: v("-Su"),
                targets: vec![],
                assume_yes: false,
                dry_run: false,
                extra: vec![]
            }
        );
        assert!(matches!(p("-Syyu"), Mode::Transaction { refresh: 2, .. }));
        assert!(matches!(
            p("-S -y -u"),
            Mode::Transaction { refresh: 1, .. }
        ));
        assert_eq!(
            p("-S neovim --needed --noconfirm"),
            Mode::Transaction {
                refresh: 0,
                op: v("-S --needed"),
                targets: v("neovim"),
                assume_yes: true,
                dry_run: false,
                extra: v("--needed")
            }
        );
        assert_eq!(
            p("-Syu --ignore linux firefox --dry-run"),
            Mode::Transaction {
                refresh: 1,
                op: v("-Su --ignore linux"),
                targets: v("firefox"),
                assume_yes: false,
                dry_run: true,
                extra: v("--ignore linux")
            }
        );
        assert!(matches!(p("-Rns foo bar"), Mode::Transaction { ref op, .. } if op == &v("-Rns")));
        assert!(
            matches!(p("--remove --recursive foo"), Mode::Transaction { ref op, .. } if op == &v("-Rs"))
        );
        assert!(matches!(
            p("-U ./foo.pkg.tar.zst"),
            Mode::Transaction { .. }
        ));
    }

    /// The pacman command lines people actually type, and where each one goes.
    #[test]
    fn common_command_lines() {
        let tx = |s: &str, want_op: &str, want_refresh: usize| match p(s) {
            Mode::Transaction { op, refresh, .. } => {
                assert_eq!(op, v(want_op), "{s}");
                assert_eq!(refresh, want_refresh, "{s}");
            }
            other => panic!("{s}: expected transaction, got {other:?}"),
        };
        tx("-Rdd foo", "-Rdd", 0);
        tx("-Rcns foo", "-Rcns", 0);
        tx("-Rsu foo", "-Rsu", 0);
        tx("-R -n -s foo", "-Rns", 0);
        tx("-Sdd foo", "-Sdd", 0);
        tx("-Sy foo", "-S", 1);
        tx("-Syuu", "-Suu", 1);
        tx("-Syu --overwrite * foo", "-Su --overwrite *", 1);
        tx("-Syu --ignore=linux", "-Su --ignore=linux", 1);
        tx("-S --asdeps foo", "-S --asdeps", 0);
        tx("-U --asdeps ./a.pkg.tar.zst", "-U --asdeps", 0);
        tx("-S -r /mnt foo", "-S -r /mnt", 0);
        tx("--sync --refresh --sysupgrade", "-Su", 1);

        let pass = |s: &str, root: bool| match p(s) {
            Mode::Passthrough { needs_root, .. } => assert_eq!(needs_root, root, "{s}"),
            other => panic!("{s}: expected passthrough, got {other:?}"),
        };
        for q in [
            "-Q",
            "-Qi foo",
            "-Qii foo",
            "-Ql foo",
            "-Qo /usr/bin/ls",
            "-Qdt",
            "-Qdtq",
            "-Qe",
            "-Qm",
            "-Qu",
            "-Qk foo",
            "-Qs foo",
            "-Qp ./a.pkg.tar.zst",
        ] {
            pass(q, false);
        }
        for q in [
            "-Ss foo", "-Si foo", "-Sii foo", "-Sl", "-Sg", "-Sp foo", "-Sup", "-Rp foo",
            "-Up ./a", "-Fl foo", "-Fx re", "-T foo", "-Dk", "-S", "-R", "-Sh",
        ] {
            pass(q, false);
        }
        for q in [
            "-Sc",
            "-Scc",
            "-Sw foo",
            "-Syuw",
            "-Sys foo",
            "-Fy",
            "-D --asdeps foo",
            "-D --asexplicit foo",
        ] {
            pass(q, true);
        }
        assert_eq!(
            p("-Syy"),
            Mode::Refresh {
                level: 2,
                extra: vec![]
            }
        );
    }

    #[test]
    fn refresh_and_passthrough() {
        assert_eq!(
            p("-Syy"),
            Mode::Refresh {
                level: 2,
                extra: vec![]
            }
        );
        assert_eq!(
            p("-Ss neovim"),
            Mode::Passthrough {
                args: v("-Ss neovim"),
                needs_root: false
            }
        );
        assert_eq!(
            p("-Si neovim"),
            Mode::Passthrough {
                args: v("-Si neovim"),
                needs_root: false
            }
        );
        assert_eq!(
            p("-Qi bash"),
            Mode::Passthrough {
                args: v("-Qi bash"),
                needs_root: false
            }
        );
        assert_eq!(
            p("-Scc"),
            Mode::Passthrough {
                args: v("-Scc"),
                needs_root: true
            }
        );
        assert_eq!(
            p("-Fy"),
            Mode::Passthrough {
                args: v("-Fy"),
                needs_root: true
            }
        );
        assert_eq!(
            p("-Rp foo"),
            Mode::Passthrough {
                args: v("-Rp foo"),
                needs_root: false
            }
        );
        assert_eq!(
            p("-S -h"),
            Mode::Passthrough {
                args: v("-S -h"),
                needs_root: false
            }
        );
        assert_eq!(
            p("-Qdtq --dry-run"),
            Mode::Passthrough {
                args: v("-Qdtq"),
                needs_root: false
            }
        );
    }
}
