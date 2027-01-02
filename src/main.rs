mod after;
mod aur;
mod aurbuild;
mod aurscan;
mod clean;
mod compat;
mod conf;
mod download;
mod exec;
mod flatpak;
mod history;
mod hold;
mod hook;
mod merge;
mod news;
mod notify;
mod offers;
mod outdated;
mod pacman;
mod plan;
mod repo;
mod search;
mod settings;
mod syncfail;
mod theme;
mod txlog;
mod ui;
mod vercmp;
mod why;

use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand};
use conf::PacConf;
use console::style;
use std::time::Instant;

#[derive(Parser)]
#[command(
    name = "pala",
    version,
    about = "A new fresh look for pacman",
    after_help = "pacman syntax works too:\n  pala -Syu            upgrade the system\n  pala -Syyu           force-refresh, then upgrade\n  pala -S neovim       install\n  pala -Rns neovim     remove with deps and config\n  pala -U ./pkg.tar.zst\n  pala -Sua            update only the AUR packages\n  pala -Qua            list pending AUR updates\n  pala aur-check       check installed AUR packages for malware\n  pala -Qu pkg         is pkg outdated? fresh, no root (exit 0 = yes)\n  pala repo add NAME --server URL --key KEY   add a repo like [frostlion]\n  pala -Ss / -Si / -Q* / -Sc / -F ...  passed straight to pacman\n\nAdd --dry-run to any transaction to only show the tables.\nAUR builds are checked for malware first; --skip-aur-check overrides.\nAdd -z (pala -Syuz, pala install -z foo) to open the whole output in a\nwindow when it ends (yad: Ctrl+F searches); pala log shows the last run any time."
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Args, Clone, Copy)]
struct TxOpts {
    /// Don't ask for confirmation
    #[arg(short = 'y', long)]
    assume_yes: bool,
    /// Show what would happen, change nothing
    #[arg(long)]
    dry_run: bool,
}

#[derive(Subcommand)]
enum RepoCmd {
    /// Add a repo: imports its key and appends it to pacman.conf
    Add {
        /// Repo name, e.g. frostlion
        name: String,
        /// Its address, e.g. 'https://host/frostlion/repo/$arch'
        #[arg(long)]
        server: Option<String>,
        /// Its signing key: a fingerprint or a key file
        #[arg(long)]
        key: Option<String>,
        /// pacman SigLevel (default with a key: Required DatabaseOptional)
        #[arg(long)]
        siglevel: Option<String>,
        /// Don't ask
        #[arg(long)]
        noconfirm: bool,
    },
    /// Remove a repo that pala added
    Remove {
        name: String,
        #[arg(long)]
        noconfirm: bool,
    },
    /// List the repos pacman uses
    List,
    /// Test whether every repo answers and lets you in; changes nothing
    Check {
        /// Accepted for habit: the check never changes anything
        #[arg(long, hide = true)]
        dry_run: bool,
    },
    /// Ask again about the repos offered on this system
    Setup {
        /// Only show what would happen
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Subcommand)]
enum Cmd {
    /// Install packages (pala -S)
    #[command(visible_alias = "i")]
    Install {
        #[arg(required = true)]
        packages: Vec<String>,
        /// Skip packages that are already up to date
        #[arg(long)]
        needed: bool,
        #[command(flatten)]
        opts: TxOpts,
    },
    /// Remove packages (pala -R)
    #[command(visible_aliases = ["rm", "r"])]
    Remove {
        #[arg(required = true)]
        packages: Vec<String>,
        /// Also remove dependencies nothing else needs (-Rs)
        #[arg(short = 's', long)]
        recursive: bool,
        #[command(flatten)]
        opts: TxOpts,
    },
    /// Refresh databases and upgrade the system (pala -Syu)
    #[command(visible_aliases = ["up", "u", "update"])]
    Upgrade {
        /// Don't refresh the sync databases first
        #[arg(long)]
        no_refresh: bool,
        #[command(flatten)]
        opts: TxOpts,
    },
    /// Show or undo past transactions
    #[command(visible_alias = "h")]
    History {
        #[command(subcommand)]
        action: Option<HistCmd>,
    },
    /// Why a package is, or would be, installed: what needs it (repos and AUR)
    Why {
        #[arg(required = true)]
        packages: Vec<String>,
    },
    /// Add, list or remove third-party pacman repos (such as [frostlion])
    #[command(subcommand)]
    Repo(RepoCmd),
    /// Check AUR packages for malware: the installed ones, or those named
    #[command(name = "aur-check")]
    AurCheck { packages: Vec<String> },
    /// Look for updates (repo, AUR, Arch News) without installing anything
    Check {
        /// Send a desktop notification when updates wait
        #[arg(long)]
        notify: bool,
    },
    /// One line for your shell: updates found by the last check
    Notice,
    /// Config backups made before merging .pacnew files, and how to restore
    Backups,
    /// The whole output of the last transaction (pacman, hooks, AUR builds)
    Log {
        /// The run before the last one
        #[arg(long)]
        previous: bool,
        /// Open it in a window (yad, or zenity) instead of the pager
        #[arg(long, short)]
        window: bool,
    },
    /// Remove orphan packages, unused Flatpak runtimes and old cached packages
    Clean {
        #[command(flatten)]
        opts: TxOpts,
    },
    /// pacdiff helper: your file on the left, the new one on the right
    /// (`sudo DIFFPROG="pala diffprog" pacdiff`)
    #[command(hide = true)]
    Diffprog { files: Vec<String> },
    /// Show the update notification and wait for a click (used by `check`)
    #[command(hide = true)]
    NotifyPopup { title: String, body: String },
    /// Hourly update checks with notifications (systemd user timer)
    Notifier {
        #[command(subcommand)]
        action: Option<NotifierCmd>,
    },
    /// Record transactions from pacman, paru, yay, arch-update ... (pacman hooks)
    Hook {
        #[command(subcommand)]
        action: Option<HookCmd>,
    },
}

#[derive(Subcommand)]
enum NotifierCmd {
    /// Show the timer and the last check (default)
    Status,
    /// Check every hour and notify
    Enable,
    /// Stop checking
    Disable,
}

#[derive(Subcommand)]
enum HookCmd {
    /// Show where the hooks are installed (default)
    Status,
    /// Install the hooks into pacman's HookDir
    Install,
    /// Remove the hooks from pacman's HookDir
    Uninstall,
    /// Run by pacman before a transaction
    #[command(hide = true)]
    Pre,
    /// Run by pacman after a transaction
    #[command(hide = true)]
    Post,
}

#[derive(Subcommand)]
enum HistCmd {
    /// List transactions (default)
    List,
    /// Show what one transaction changed
    Info { id: u32 },
    /// Reverse a transaction
    Undo {
        id: u32,
        #[command(flatten)]
        opts: TxOpts,
    },
}

fn main() {
    // Die quietly on a closed pipe (`pala -Ss foo | head`) instead of panicking.
    // SAFETY: called before any threads exist.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
    let result = run();
    if let Err(e) = &result {
        txlog::line(format!("error: {e:#}"));
    }
    if txlog::wants_window(result.is_ok()) {
        offer_viewer();
    }
    // before drop_user_env: the window needs your desktop's variables
    txlog::finish(result.is_ok());
    aurbuild::drop_user_env();
    if let Err(e) = result {
        eprintln!("{} {e:#}", style("error:").red().bold());
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let raw = aurscan::take_flag(txlog::take_flag(std::env::args().skip(1).collect()));
    if compat::is_pacman_style(&raw) {
        return run_pacman_style(&raw);
    }
    let cli = Cli::parse_from(std::iter::once("pala".to_string()).chain(raw));
    let needs_root = match &cli.cmd {
        Cmd::Install { opts, .. }
        | Cmd::Remove { opts, .. }
        | Cmd::Upgrade { opts, .. }
        | Cmd::Clean { opts } => !opts.dry_run,
        Cmd::History {
            action: Some(HistCmd::Undo { opts, .. }),
        } => !opts.dry_run,
        Cmd::Hook {
            action: Some(HookCmd::Install | HookCmd::Uninstall),
        } => true,
        _ => false,
    };
    if needs_root {
        ensure_root()?;
    }
    let label: String = std::env::args().skip(1).collect::<Vec<_>>().join(" ");

    match cli.cmd {
        Cmd::Install {
            packages,
            needed,
            opts,
        } => {
            let mut op = vec!["-S".to_string()];
            if needed {
                op.push("--needed".into());
            }
            transaction(&label, vec![(op, packages)], opts)
        }
        Cmd::Remove {
            packages,
            recursive,
            opts,
        } => {
            let op = if recursive { "-Rs" } else { "-R" };
            transaction(&label, vec![(vec![op.into()], packages)], opts)
        }
        Cmd::Upgrade { no_refresh, opts } => {
            if opts.dry_run {
                println!(
                    "{}",
                    style("dry run: using the current sync databases").dim()
                );
            } else if !no_refresh {
                refresh(1, &[], opts.assume_yes)?;
            }
            transaction(&label, vec![(vec!["-Su".into()], vec![])], opts)
        }
        Cmd::History { action } => match action.unwrap_or(HistCmd::List) {
            HistCmd::List => history::print_list(),
            HistCmd::Info { id } => history::print_info(id),
            HistCmd::Undo { id, opts } => {
                let conf = PacConf::load()?;
                let specs = history::undo_specs(id, &conf)?;
                if specs.is_empty() {
                    println!("{} Nothing to undo.", style("::").blue().bold());
                    return Ok(());
                }
                transaction(&label, specs, opts)
            }
        },
        Cmd::Why { packages } => why::run(&packages),
        Cmd::AurCheck { packages } => aurbuild::check_installed(&packages),
        Cmd::Repo(RepoCmd::Add {
            name,
            server,
            key,
            siglevel,
            noconfirm,
        }) => repo::add(repo::Add {
            name,
            server,
            key,
            siglevel,
            assume_yes: noconfirm,
        }),
        Cmd::Repo(RepoCmd::Remove { name, noconfirm }) => repo::remove(&name, noconfirm),
        Cmd::Repo(RepoCmd::List) => repo::list(),
        Cmd::Repo(RepoCmd::Check { .. }) => offers::check(),
        Cmd::Repo(RepoCmd::Setup { dry_run }) => offers::setup(dry_run),
        Cmd::Check { notify } => notify::check(notify),
        Cmd::Notice => notify::notice(),
        Cmd::Diffprog { files } => after::diffprog(&files),
        Cmd::Backups => merge::list(),
        Cmd::Log { previous, window } => txlog::show(previous, window),
        Cmd::Clean { opts } => cleanup(opts, true),
        Cmd::NotifyPopup { title, body } => notify::popup(&title, &body),
        Cmd::Notifier { action } => match action.unwrap_or(NotifierCmd::Status) {
            NotifierCmd::Status => notify::status(),
            NotifierCmd::Enable => notify::enable(),
            NotifierCmd::Disable => notify::disable(),
        },
        Cmd::Hook { action } => match action.unwrap_or(HookCmd::Status) {
            HookCmd::Status => hook::status(),
            HookCmd::Install => hook::install(),
            HookCmd::Uninstall => hook::uninstall(),
            // Never fail pacman's transaction: report and exit 0.
            when @ (HookCmd::Pre | HookCmd::Post) => {
                let r = if matches!(when, HookCmd::Pre) {
                    hook::pre()
                } else {
                    hook::post()
                };
                if let Err(e) = r {
                    ui::warn(format!("pala hook: {e:#}"));
                }
                Ok(())
            }
        },
    }
}

/// `pala -Syu`, `pala -S foo`, `pala -Rns foo`, `pala -Ss foo`...
fn run_pacman_style(raw: &[String]) -> Result<()> {
    let label = raw.join(" ");
    if let Some((terms, quiet)) = search::args(raw) {
        return search::run(&terms, quiet);
    }
    if let Some(quiet) = aur::qua_args(raw) {
        return aur::print_updates(quiet);
    }
    if let Some((targets, quiet)) = outdated::args(raw) {
        return outdated::run(&targets, quiet);
    }
    match compat::parse(raw) {
        compat::Mode::Passthrough { args, needs_root } => passthrough(&args, needs_root),
        compat::Mode::Refresh { level, extra } => {
            ensure_root()?;
            refresh(level, &extra, raw.iter().any(|a| a == "--noconfirm"))
        }
        compat::Mode::Transaction {
            refresh: level,
            op,
            targets,
            assume_yes,
            dry_run,
            extra,
        } => {
            if !dry_run {
                ensure_root()?;
                if level > 0 {
                    refresh(level, &extra, assume_yes)?;
                }
            } else if level > 0 {
                println!(
                    "{}",
                    style("dry run: using the current sync databases").dim()
                );
            }
            transaction(
                &label,
                vec![(op, targets)],
                TxOpts {
                    assume_yes,
                    dry_run,
                },
            )
        }
    }
}

/// Run pacman as-is (through sudo if it needs root) and exit with its status.
fn passthrough(args: &[String], needs_root: bool) -> Result<()> {
    use std::os::unix::process::CommandExt;
    // SAFETY: geteuid has no preconditions.
    let root = unsafe { libc::geteuid() } == 0 || std::env::var_os("PALA_SKIP_ROOT").is_some();
    let mut cmd = if needs_root && !root {
        let mut c = std::process::Command::new("sudo");
        c.arg("--").arg(pacman::bin());
        c
    } else {
        std::process::Command::new(pacman::bin())
    };
    let err = cmd.args(args).exec();
    Err(err).context("failed to run pacman")
}

/// `-Sy` (level 1) or `-Syy` (level 2, force).
fn refresh(level: usize, extra: &[String], assume_yes: bool) -> Result<()> {
    PacConf::load()?.ensure_unlocked(assume_yes)?;
    offers::first_run(assume_yes);
    exec::sync_dbs(level, extra)
}

/// `-Su` and friends: a full system upgrade.
fn is_sysupgrade(op: &[String]) -> bool {
    op.first()
        .is_some_and(|o| o.starts_with("-S") && !o.starts_with("--") && o.contains('u'))
        || op.iter().any(|o| o == "--sysupgrade")
}

/// `-Sua` (`--sysupgrade --aur`), as in yay and paru: update the AUR
/// packages only. Returns the op without the `a` and `u` (what is left,
/// `-S` with targets, installs as usual), or `None` for anything else.
fn strip_aur_only(op: &[String]) -> Option<Vec<String>> {
    let first = op.first()?;
    let short = first.starts_with("-S") && !first.starts_with("--");
    let aur = (short && first.contains('a')) || op.iter().any(|o| o == "--aur");
    if !aur || !is_sysupgrade(op) {
        return None;
    }
    Some(
        op.iter()
            .filter(|o| !matches!(o.as_str(), "--aur" | "--sysupgrade"))
            .map(|o| {
                if o == first && short {
                    o.chars().filter(|&c| c != 'a' && c != 'u').collect()
                } else {
                    o.clone()
                }
            })
            .collect(),
    )
}

fn transaction(label: &str, specs: Vec<(Vec<String>, Vec<String>)>, opts: TxOpts) -> Result<()> {
    let conf = PacConf::load()?;
    // -Sua: AUR updates (and any targets), no repo upgrade.
    let mut aur_only = false;
    let specs: Vec<(Vec<String>, Vec<String>)> = specs
        .into_iter()
        .filter_map(|(op, targets)| match strip_aur_only(&op) {
            Some(op) => {
                aur_only = true;
                (!targets.is_empty()).then_some((op, targets))
            }
            None => Some((op, targets)),
        })
        .collect();
    if aur_only && !aur::enabled() {
        anyhow::bail!("-Sua updates AUR packages, but the AUR is off (aur = no in pala.conf)");
    }
    let sysupgrade = specs.iter().any(|(op, _)| is_sysupgrade(op));
    if sysupgrade {
        news::show_unseen(opts.dry_run);
    }
    let requested = specs.clone();
    let mut specs = specs;
    // AUR packages named in an install are taken out of the pacman step.
    let needed = specs
        .iter()
        .any(|(op, _)| op.iter().any(|o| o == "--needed"));
    let mut aur_targets: Vec<String> = Vec::new();
    if aur::enabled() {
        let install = |op: &[String]| op.first().is_some_and(|o| o.starts_with("-S"));
        for (op, targets) in specs.iter_mut() {
            if install(op) && !targets.is_empty() {
                let (repo, from_aur) = aur::split_targets(targets)?;
                *targets = repo;
                aur_targets.extend(from_aur);
            }
        }
        if !aur_targets.is_empty() {
            specs.retain(|(op, t)| !(install(op) && !is_sysupgrade(op) && t.is_empty()));
        }
    }
    let mut blocked: Vec<pacman::Notice> = Vec::new();
    let hold = |specs: &mut Vec<(Vec<String>, Vec<String>)>, new: &[pacman::Notice]| {
        for n in new {
            if let pacman::Notice::Blocked { name, .. } | pacman::Notice::Waiting { name, .. } = n {
                for (op, _) in specs.iter_mut().filter(|(op, _)| is_sysupgrade(op)) {
                    op.push("--ignore".into());
                    op.push(name.clone());
                }
            }
        }
    };
    let steps = loop {
        let sp = ui::spinner("Resolving dependencies...");
        let steps: Result<Vec<plan::Step>> = specs
            .iter()
            .cloned()
            .map(|(op, t)| plan::plan_step(&conf, op, t))
            .collect();
        sp.finish_and_clear();
        match steps {
            Ok(s) => {
                // pacman accepts this plan, but upgrades built for a library
                // held back may not say so in their dependencies.
                let held: Vec<String> = blocked
                    .iter()
                    .filter_map(|n| match n {
                        pacman::Notice::Blocked { name, .. }
                        | pacman::Notice::Waiting { name, .. } => Some(name.clone()),
                        _ => None,
                    })
                    .collect();
                let upgrades = s
                    .iter()
                    .filter(|s| is_sysupgrade(&s.op))
                    .flat_map(|s| &s.changes)
                    .filter(|c| c.action == plan::Action::Upgrade)
                    .map(|c| c.name.as_str())
                    .collect();
                let new: Vec<pacman::Notice> = hold::dependents(&held, &upgrades)
                    .into_iter()
                    .map(|(name, needs)| pacman::Notice::Waiting {
                        name,
                        dependency: String::new(),
                        needs: Some(needs),
                    })
                    .collect();
                if new.is_empty() {
                    break s;
                }
                hold(&mut specs, &new);
                blocked.extend(new);
            }
            Err(e) => {
                // A system upgrade that would break another package: hold the
                // culprit back and upgrade the rest, as `--ignore pkg` would.
                if !sysupgrade {
                    return Err(e);
                }
                let msg = format!("{e:#}");
                let mut found = pacman::parse_blockers(&msg);
                // Upgrades that need the new version of something held back
                // wait with it; their installed versions still fit.
                let waiting = pacman::parse_unsatisfied(&msg);
                if !waiting.is_empty() {
                    let installed = pacman::installed_versions().unwrap_or_default();
                    found.extend(
                        waiting
                            .into_iter()
                            .filter(|(name, _)| installed.contains_key(name))
                            .map(|(name, dependency)| pacman::Notice::Waiting {
                                needs: aur::repo_provider(&dependency),
                                name,
                                dependency,
                            }),
                    );
                }
                let new: Vec<pacman::Notice> =
                    found.into_iter().filter(|n| !blocked.contains(n)).collect();
                if new.is_empty() {
                    return Err(e);
                }
                hold(&mut specs, &new);
                blocked.extend(new);
            }
        }
    };
    let mut steps: Vec<plan::Step> = steps
        .into_iter()
        .filter(|s| !s.changes.is_empty())
        .collect();
    // Packages the repo step holds back (blocked, or --ignore) stay held.
    let mut held: Vec<String> = specs
        .iter()
        .filter(|(op, _)| is_sysupgrade(op))
        .flat_map(|(op, _)| plan::cli_values(op, "--ignore"))
        .collect();
    held.sort();
    held.dedup();

    // AUR last: its builds may need the new repo packages.
    let mut aur_names = aur_targets;
    let mut versions = std::collections::HashMap::new();
    if (sysupgrade || aur_only) && aur::enabled() {
        let sp = ui::spinner("Checking AUR updates...");
        let found = aur::updates(&held);
        sp.finish_and_clear();
        match found {
            Ok(updates) => {
                for (name, _, new) in updates {
                    if new == aur::LATEST_COMMIT {
                        versions.insert(name.clone(), new);
                    }
                    if !aur_names.contains(&name) {
                        aur_names.push(name);
                    }
                }
            }
            Err(e) => ui::warn(format!("AUR check failed: {e:#}")),
        }
    }
    let mut aur_plan = aur::AurPlan::default();
    if !aur_names.is_empty() {
        let sp = ui::spinner("Resolving AUR dependencies...");
        let resolved = aur::resolve(&aur_names, &versions, needed);
        sp.finish_and_clear();
        aur_plan = resolved?;
        // A repo upgrade held back because an AUR package pins the old
        // version goes in together with that package's new build.
        for n in &blocked {
            if let pacman::Notice::Blocked {
                name, required_by, ..
            } = n
                && aur_plan.builds_package(required_by)
                && !aur_plan.with.contains(name)
            {
                aur_plan.with.push(name.clone());
            }
        }
        // ... and so do the upgrades that were only waiting for it.
        loop {
            let before = aur_plan.with.len();
            for n in &blocked {
                if let pacman::Notice::Waiting {
                    name,
                    needs: Some(needs),
                    ..
                } = n
                    && aur_plan.with.contains(needs)
                    && !aur_plan.with.contains(name)
                {
                    aur_plan.with.push(name.clone());
                }
            }
            if aur_plan.with.len() == before {
                break;
            }
        }
        if !aur_plan.repo_deps.is_empty() {
            let deps = plan::plan_step(
                &conf,
                vec!["-S".into(), "--asdeps".into(), "--needed".into()],
                aur_plan.repo_deps.clone(),
            )?;
            if !deps.changes.is_empty() {
                steps.push(deps);
            }
        }
        if !aur_plan.is_empty() {
            steps.push(aur_plan.step());
        }
    }
    // A leftover blocks it: removing that lets the whole upgrade in.
    if !opts.dry_run && !opts.assume_yes {
        let leftovers = leftover_blockers(&blocked, &aur_plan);
        if !leftovers.is_empty() {
            let names = leftovers.join(" ");
            println!(
                "\n{} {} {}",
                style("::").blue().bold(),
                style(format!("{names} blocks part of this upgrade")).bold(),
                style("(installed as a dependency, needed by nothing now, not in the repos)").dim()
            );
            println!("   Remove it for the full upgrade, or answer n to hold packages back.");
            transaction(
                &format!("-Rns {names}"),
                vec![(vec!["-Rns".into()], leftovers.clone())],
                opts,
            )?;
            let installed = pacman::installed_versions()?;
            if leftovers.iter().any(|n| !installed.contains_key(n)) {
                return transaction(label, requested, opts);
            }
        }
    }
    if sysupgrade && flatpak::enabled() {
        let sp = ui::spinner("Checking Flatpak updates...");
        let flatpak_step = flatpak::plan();
        sp.finish_and_clear();
        steps.extend(flatpak_step);
    }
    let notices: Vec<pacman::Notice> = blocked
        .iter()
        .cloned()
        .chain(steps.iter().flat_map(|s| s.notices.clone()))
        .collect();
    if steps.is_empty() {
        ui::print_plan(&[], &notices);
        println!("\n{} Nothing to do.", style("::").blue().bold());
        if sysupgrade && !opts.dry_run && settings::settings().cleanup {
            cleanup(opts, false)?;
        }
        return Ok(());
    }

    ui::print_plan(&steps, &notices);
    ui::print_total(&steps);
    if !aur_plan.build_only.is_empty() {
        println!(
            "{} {}",
            style("::").blue().bold(),
            style(format!(
                "only needed to build the AUR packages: {}",
                aur_plan.build_only.join(" ")
            ))
            .dim()
        );
    }
    if opts.dry_run {
        return Ok(());
    }
    if !opts.assume_yes && !ui::confirm("Do you want to continue?")? {
        println!("Aborted.");
        return Ok(());
    }
    if !aur_plan.is_empty() {
        aurbuild::fetch(&aur_plan)?;
        if !aurbuild::check(&aur_plan, opts.assume_yes)? {
            println!("Aborted.");
            return Ok(());
        }
        if !aurbuild::review(&aur_plan, opts.assume_yes)? {
            println!("Aborted.");
            return Ok(());
        }
    }
    conf.ensure_unlocked(opts.assume_yes)?;

    let start = Instant::now();
    let all: Vec<&plan::Change> = steps.iter().flat_map(|s| &s.changes).collect();
    let downloaded = download::fetch(&all, &conf)?;

    let mut done: Vec<plan::Step> = Vec::new();
    let mut aur_done: Vec<plan::Step> = Vec::new();
    let mut failure = None;
    for step in &steps {
        if aur::is_aur(step) {
            let (ran, err) = aurbuild::build_all(&aur_plan, &conf, opts.assume_yes);
            done.extend(ran);
            if let Some(e) = err {
                failure = Some(e);
                break;
            }
            continue;
        }
        if flatpak::is_flatpak(step) {
            match flatpak::upgrade(step) {
                Ok(()) => aur_done.push(step.clone()),
                Err(e) => {
                    failure = Some(e);
                    break;
                }
            }
            continue;
        }
        match exec::run_step(step, opts.assume_yes) {
            Ok(real) => done.push(real),
            Err(e) => {
                failure = Some(e);
                break;
            }
        }
    }
    if !done.is_empty() {
        let changes = done.iter().flat_map(|s| s.changes.clone()).collect();
        match history::record(&format!("pala {label}"), changes) {
            Ok(id) => println!("{}", style(format!("Saved as history entry #{id}")).dim()),
            Err(e) => ui::warn(format!("could not save history: {e:#}")),
        }
    }
    if let Some(e) = failure {
        return Err(e);
    }
    let all_done: Vec<plan::Step> = done.into_iter().chain(aur_done).collect();
    ui::print_summary(start.elapsed(), downloaded, &all_done);
    ui::print_my_tools(&all_done);
    aurscan::print_result();
    // AUR packages went in: let aur-malware-check (if installed) look too.
    if !aur_plan.is_empty() {
        aurscan::forensic();
    }
    if all_done.iter().any(|s| !s.is_remove()) {
        let changed: Vec<String> = all_done
            .iter()
            .flat_map(|s| &s.changes)
            .filter(|c| c.action != plan::Action::Remove)
            .map(|c| c.name.clone())
            .collect();
        after::report(
            !opts.assume_yes && std::io::IsTerminal::is_terminal(&std::io::stdin()),
            &changed,
        );
    }
    if sysupgrade && settings::settings().cleanup {
        cleanup(opts, false)?;
    }
    Ok(())
}

/// Packages that block an upgrade and that nothing needs: installed as
/// dependencies, required by nothing, in no repo, and not rebuilt in this run.
fn leftover_blockers(blocked: &[pacman::Notice], aur_plan: &aur::AurPlan) -> Vec<String> {
    let mut out: Vec<String> = blocked
        .iter()
        .filter_map(|n| match n {
            pacman::Notice::Blocked { required_by, .. } => Some(required_by.clone()),
            _ => None,
        })
        .collect();
    if out.is_empty() {
        return out;
    }
    let orphans = clean::orphans();
    let repos = pacman::sync_versions();
    out.sort();
    out.dedup();
    out.retain(|n| orphans.contains(n) && !repos.contains_key(n) && !aur_plan.builds_package(n));
    out
}

/// Orphans, unused Flatpak runtimes and old cached packages: after -Syu
/// (only asks, never removes with -y there), or `pala clean`.
fn cleanup(opts: TxOpts, explicit: bool) -> Result<()> {
    let conf = PacConf::load()?;
    let interactive =
        !opts.dry_run && !opts.assume_yes && std::io::IsTerminal::is_terminal(&std::io::stdin());
    let auto = explicit && opts.assume_yes && !opts.dry_run;
    let orphans = clean::run(&conf, interactive, auto, explicit)?;
    if !orphans.is_empty() {
        let label = format!("-Rns {}", orphans.join(" "));
        // Already asked: show the plan and go.
        let opts = TxOpts {
            assume_yes: true,
            ..opts
        };
        transaction(&label, vec![(vec!["-Rns".into()], orphans)], opts)?;
    }
    Ok(())
}

/// Re-run pala through sudo for commands that change the system.
/// The window needs yad (or zenity): offer to install yad, at the end of
/// the run so it goes in with fresh sync databases (after `-Syuz`), never a
/// partial upgrade. `-y` / `--noconfirm` installs it without asking.
fn offer_viewer() {
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    match txlog::viewer() {
        Some("yad") => return,
        Some(_) => {
            println!(
                "{}",
                style(
                    "tip: install yad for a window you can search with Ctrl+F (sudo pala -S yad)"
                )
                .dim()
            );
            return;
        }
        None => {}
    }
    // pacman style has only --noconfirm (its -y is a refresh); the
    // subcommands also take -y / --assume-yes.
    let args: Vec<String> = std::env::args().skip(1).collect();
    let pacman_style = compat::is_pacman_style(&args);
    let assume_yes = args.iter().any(|a| {
        a == "--noconfirm"
            || (!pacman_style
                && (a == "--assume-yes"
                    || (a.starts_with('-') && !a.starts_with("--") && a.contains('y'))))
    });
    println!(
        "\n{} yad is not installed: it shows this run in a window you can search (Ctrl+F).",
        style("::").blue().bold()
    );
    let yes = assume_yes || ui::confirm("Install yad now?").unwrap_or(false);
    if !yes {
        println!(
            "{}",
            style("Skipped: pala log shows this run in the terminal.").dim()
        );
        return;
    }
    let opts = TxOpts {
        assume_yes: true,
        dry_run: false,
    };
    let specs = vec![(
        vec!["-S".to_string(), "--needed".to_string()],
        vec!["yad".to_string()],
    )];
    if let Err(e) = transaction("pala -S yad", specs, opts) {
        ui::warn(format!("yad was not installed: {e:#}"));
    }
}

fn ensure_root() -> Result<()> {
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } == 0 || std::env::var_os("PALA_SKIP_ROOT").is_some() {
        return Ok(());
    }
    use std::os::unix::process::CommandExt;
    let exe = std::env::current_exe().context("cannot find the pala binary")?;
    let mut cmd = std::process::Command::new("sudo");
    cmd.arg("--");
    // sudo drops the environment: keep it for AUR builds (see aurbuild).
    if let Some(saved) = aurbuild::save_user_env() {
        cmd.arg("env")
            .arg(format!("{}={}", aurbuild::USER_ENV, saved.display()));
    }
    let err = cmd.arg(exe).args(std::env::args_os().skip(1)).exec();
    Err(err).context("failed to re-run with sudo")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_aur_only_upgrade() {
        let v = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
        assert_eq!(strip_aur_only(&v("-Sua")), Some(v("-S")));
        assert_eq!(strip_aur_only(&v("-Sau --needed")), Some(v("-S --needed")));
        assert_eq!(strip_aur_only(&v("-S --sysupgrade --aur")), Some(v("-S")));
        assert_eq!(strip_aur_only(&v("-Su")), None);
        assert_eq!(strip_aur_only(&v("-Sa")), None);
        assert_eq!(strip_aur_only(&v("-Rns")), None);
    }
}
