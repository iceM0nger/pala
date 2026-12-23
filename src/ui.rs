//! Tables, prompts, spinners and the final summary.
use crate::pacman::Notice;
use crate::plan::{Action, Change, Step};
use crate::theme::{Paint, Theme, theme};
use comfy_table::presets::NOTHING;
use comfy_table::{Attribute, Cell, ContentArrangement, Table};
use console::style;
use indicatif::{BinaryBytes, ProgressBar, ProgressStyle};
use std::io::{self, BufRead, Write};
use std::time::Duration;

pub fn bytes(n: u64) -> String {
    BinaryBytes(n).to_string()
}

pub fn signed_bytes(n: i64) -> String {
    let sign = if n < 0 { "-" } else { "+" };
    format!("{sign}{}", bytes(n.unsigned_abs()))
}

/// What the right side of a framed bar shows.
pub enum Frame {
    /// `100.0% • 00:00:03 • 13/13`
    Count,
    /// `100.0% • 12.3 MiB/s • 00:00:04` (bytes; speed and time left)
    Bytes,
}

/// A Nala-style progress bar: a full-width colored box around
/// `✓ Prefix  message  ━━━━━━━━━━  100.0% • ...`.
/// It stays on screen when finished; the spinner turns into ✓.
pub fn framed_bar(len: u64, kind: Frame) -> ProgressBar {
    let th = theme();
    let cols = console::Term::stderr().size().1 as usize;
    let w = cols.clamp(60, 500) - 1;
    let side = th.frame.paint("│", false);
    let top = th.frame.paint(&format!("╭{}╮", "─".repeat(w - 2)), false);
    let bottom = th.frame.paint(&format!("╰{}╯", "─".repeat(w - 2)), false);
    let (pct, bar, empty) = (th.percent.dotted(), th.bar.dotted(), th.bar_empty.dotted());

    let digits = len.max(1).to_string().len();
    let full = match kind {
        Frame::Count => (
            format!("{{pct:>6.{pct}}} • {{elapsed_precise}} • {{pos:>{digits}}}/{{len:<{digits}}}"),
            6 + 3 + 8 + 3 + 2 * digits + 1,
        ),
        Frame::Bytes => (
            format!("{{pct:>6.{pct}}} • {{binary_bytes_per_sec:>12}} • {{eta_precise}}"),
            6 + 3 + 12 + 3 + 8,
        ),
    };
    let short = (format!("{{pct:>6.{pct}}}"), 6);
    // "│ " + spinner + " " + prefix(12) + " " + [msg + " "] + BAR + " " + tail + " │"
    let base = |tail_len: usize| 2 + 1 + 1 + 12 + 1 + 1 + tail_len + 2;
    const MIN_BAR: usize = 8;
    // Narrow terminals: shrink the message first, then drop time/count.
    let (tail, tail_len) = if w >= base(full.1) + MIN_BAR {
        full
    } else {
        short
    };
    let room = w.saturating_sub(base(tail_len));
    let msg_w = room.saturating_sub(MIN_BAR + 1).min(20);
    let msg = if msg_w > 0 {
        format!("{{msg:{msg_w}!}} ")
    } else {
        String::new()
    };
    let bar_w = room
        .saturating_sub(if msg_w > 0 { msg_w + 1 } else { 0 })
        .max(3);
    let template = format!(
        "{top}\n{side} {{spinner:.green}} {{prefix:<12.bold.{pct}}} {msg}{{bar:{bar_w}.{bar}/{empty}}} {tail} {side}\n{bottom}"
    );
    let style = ProgressStyle::with_template(&template)
        .unwrap_or_else(|_| ProgressStyle::default_bar())
        .with_key(
            "pct",
            |s: &indicatif::ProgressState, w: &mut dyn std::fmt::Write| {
                let _ = write!(w, "{:.1}%", s.fraction() * 100.0);
            },
        )
        .progress_chars("━━─")
        .tick_strings(&["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏", "✓"]);
    let pb = ProgressBar::new(len);
    pb.set_style(style);
    pb
}

pub fn spinner(msg: &str) -> ProgressBar {
    let pb = ProgressBar::new_spinner();
    pb.set_style(ProgressStyle::with_template("{spinner:.cyan} {msg}").unwrap());
    pb.set_message(msg.to_string());
    pb.enable_steady_tick(Duration::from_millis(80));
    pb
}

/// A borderless table: just aligned columns, header dimmed.
pub fn new_table(headers: &[&str]) -> Table {
    let mut t = plain_table();
    t.set_header(
        headers
            .iter()
            .map(|h| Cell::new(h).add_attribute(Attribute::Dim)),
    );
    t
}

fn plain_table() -> Table {
    let mut t = Table::new();
    t.load_preset(NOTHING)
        .set_content_arrangement(ContentArrangement::Disabled);
    t
}

struct Section {
    action: Action,
    title: &'static str,
    paint: fn(&Theme) -> Paint,
}

const SECTIONS: [Section; 5] = [
    Section {
        action: Action::Install,
        title: "Installing",
        paint: |t| t.installing,
    },
    Section {
        action: Action::Upgrade,
        title: "Upgrading",
        paint: |t| t.upgrading,
    },
    Section {
        action: Action::Downgrade,
        title: "Downgrading",
        paint: |t| t.downgrading,
    },
    Section {
        action: Action::Reinstall,
        title: "Reinstalling",
        paint: |t| t.reinstalling,
    },
    Section {
        action: Action::Remove,
        title: "Removing",
        paint: |t| t.removing,
    },
];

/// Columns shared by every section, so they all line up:
/// name | old version | arrow | new version | repo | size
const COLS: usize = 6;
const SIZE_COL: usize = 5;

#[derive(Clone, Default)]
struct Field {
    text: String,
    paint: Option<Paint>,
    bold: bool,
}

fn field(text: impl Into<String>, paint: Paint) -> Field {
    Field {
        text: text.into(),
        paint: Some(paint),
        bold: false,
    }
}

fn blank() -> Field {
    Field::default()
}

type Row = [Field; COLS];

struct Block {
    title: String,
    rows: Vec<Row>,
    /// Lines printed under the rows, outside the grid.
    foot: Vec<String>,
}

/// Where the changed part of `new` starts, compared with `old`: at the
/// beginning of the first version component that differs (after `.`, `-`,
/// `:`, `~`, `+` or `_`), so 9.1.17 -> 9.1.18 marks "18", not just "8".
pub fn diff_start(old: &str, new: &str) -> usize {
    let first = old
        .char_indices()
        .zip(new.char_indices())
        .find(|((_, a), (_, b))| a != b)
        .map(|(_, (i, _))| i)
        .unwrap_or_else(|| old.len().min(new.len()));
    if first >= new.len() {
        return new.len();
    }
    let seps = ['.', '-', ':', '~', '+', '_'];
    // The change begins with a separator (1.0 -> 1.0.1): mark what follows it.
    if new[first..].starts_with(seps) {
        return first + 1;
    }
    new[..first].rfind(seps).map_or(0, |i| i + 1)
}

/// A new version with the part that changed in the `version_diff` color.
fn version_field(old: &str, new: &str) -> Field {
    let th = theme();
    if old.is_empty() || old == new {
        return field(new, th.new_version);
    }
    let at = diff_start(old, new);
    Field {
        text: format!(
            "{}{}",
            th.new_version.paint(&new[..at], false),
            th.version_diff.paint(&new[at..], false)
        ),
        paint: None,
        bold: false,
    }
}

/// The new version with its changed part in `version_diff`, as text.
pub fn version_field_text(old: &str, new: &str) -> String {
    let f = version_field(old, new);
    match f.paint {
        Some(p) => p.paint(&f.text, f.bold),
        None => f.text,
    }
}

/// One line of the install log, Nala style:
/// `Upgrading:    libffi (3.8.3-1.1) over (3.8.2-1.1)`.
pub fn install_line(verb: &str, name: &str, old: Option<&str>, new: Option<&str>) -> String {
    let th = theme();
    let (label, paint) = match verb {
        "installing" => ("Installing:", th.installing),
        "building" => ("Building:", th.installing),
        "upgrading" => ("Upgrading:", th.upgrading),
        "downgrading" => ("Downgrading:", th.downgrading),
        "reinstalling" => ("Reinstalling:", th.reinstalling),
        "removing" => ("Removing:", th.removing),
        _ => (verb, th.installing),
    };
    let ver = |v: &str| format!("({})", th.percent.paint(v, false));
    let versions = match (verb, old, new) {
        ("upgrading" | "downgrading", Some(o), Some(n)) => format!(" {} over {}", ver(n), ver(o)),
        ("removing", Some(o), _) => format!(" {}", ver(o)),
        (_, _, Some(n)) => format!(" {}", ver(n)),
        (_, Some(o), None) => format!(" {}", ver(o)),
        _ => String::new(),
    };
    // pad the label as plain text, then color it, so the names line up
    let pad = " ".repeat(14usize.saturating_sub(label.len()));
    format!("{}{pad}{name}{versions}", paint.paint(label, true))
}

fn name_field(name: &str) -> Field {
    Field {
        bold: true,
        ..field(name, theme().name)
    }
}

fn change_row(c: &Change) -> Row {
    let th = theme();
    let old = || field(c.old_version.clone().unwrap_or_default(), th.old_version);
    let new = || field(c.new_version.clone().unwrap_or_default(), th.new_version);
    let repo = || field(&c.repo, th.repo);
    // AUR packages are built locally: no download size to show.
    let size = |n: u64| {
        if c.repo == "aur" || c.repo.starts_with("flatpak") {
            blank()
        } else {
            field(bytes(n), th.size)
        }
    };
    match c.action {
        Action::Upgrade | Action::Downgrade => [
            name_field(&c.name),
            old(),
            field("→", th.arrow),
            version_field(
                c.old_version.as_deref().unwrap_or(""),
                c.new_version.as_deref().unwrap_or(""),
            ),
            repo(),
            size(c.dl_size),
        ],
        Action::Install => [
            name_field(&c.name),
            blank(),
            blank(),
            new(),
            repo(),
            size(c.dl_size),
        ],
        // Name and repo in the reinstall colors, version in the new-version column, no size.
        Action::Reinstall => [
            Field {
                bold: true,
                ..field(&c.name, th.reinstall_name)
            },
            blank(),
            blank(),
            new(),
            field(&c.repo, th.reinstall_repo),
            blank(),
        ],
        Action::Remove => [
            name_field(&c.name),
            old(),
            blank(),
            blank(),
            blank(),
            size(c.isize_old),
        ],
    }
}

/// `:: Upgrading`, pacman-style. Counts live in the Total line.
fn header(paint: Paint, title: &str, note: &str) -> String {
    let mut h = format!("{} {}", style("::").blue().bold(), paint.paint(title, true));
    if !note.is_empty() {
        h.push_str(&format!(" {}", style(note).dim()));
    }
    h
}

/// Every section of the plan (changes, then what pacman left alone) as one
/// aligned grid. Other pacman warnings are printed after it.
pub fn print_plan(steps: &[Step], notices: &[Notice]) {
    let th = theme();
    let all: Vec<&Change> = steps.iter().flat_map(|s| &s.changes).collect();
    let mut blocks: Vec<Block> = Vec::new();

    for sec in &SECTIONS {
        let mut items: Vec<&&Change> = all.iter().filter(|c| c.action == sec.action).collect();
        if items.is_empty() {
            continue;
        }
        items.sort_by(|a, b| a.name.cmp(&b.name));
        blocks.push(Block {
            title: header((sec.paint)(th), sec.title, ""),
            rows: items.iter().map(|c| change_row(c)).collect(),
            foot: vec![],
        });
    }

    let (mut kept, mut skipped, mut held, mut others) = (vec![], vec![], vec![], vec![]);
    let (mut blocked, mut blocked_foot) = (vec![], vec![]);
    let blocked_names: Vec<&str> = notices
        .iter()
        .filter_map(|n| match n {
            Notice::Blocked { name, .. } | Notice::Waiting { name, .. } => Some(name.as_str()),
            _ => None,
        })
        .collect();
    let installed = if blocked_names.is_empty() {
        Default::default()
    } else {
        crate::pacman::installed_versions().unwrap_or_default()
    };
    for n in notices {
        match n {
            // repo version  <  installed version
            Notice::Newer {
                name,
                local,
                repo,
                repo_version,
            } => kept.push([
                name_field(name),
                field(repo_version, th.old_version),
                field("<", th.arrow),
                field(local, th.new_version),
                field(repo, th.repo),
                blank(),
            ]),
            Notice::UpToDate {
                name,
                version,
                skipped: true,
            } => skipped.push([
                name_field(name),
                blank(),
                blank(),
                field(version, th.new_version),
                blank(),
                blank(),
            ]),
            // Held back by pala because it is blocked: shown under Blocked.
            Notice::Ignored { name, .. } if blocked_names.contains(&name.as_str()) => {}
            Notice::Ignored { name, old, new } => held.push([
                name_field(name),
                field(old, th.old_version),
                field("→", th.arrow),
                version_field(old, new),
                field("ignored", th.arrow),
                blank(),
            ]),
            Notice::Waiting {
                name,
                dependency,
                needs,
            } => {
                let old = installed.get(name).cloned().unwrap_or_default();
                // pacman's "ignoring package upgrade" names the new version.
                let new = notices
                    .iter()
                    .find_map(|n| match n {
                        Notice::Ignored { name: x, new, .. } if x == name => Some(new.as_str()),
                        _ => None,
                    })
                    .unwrap_or("");
                blocked.push([
                    field(name, th.removing),
                    field(old.clone(), th.old_version),
                    field("→", th.arrow),
                    version_field(&old, new),
                    field("waits", th.arrow),
                    blank(),
                ]);
                blocked_foot.push(match needs {
                    Some(p) if dependency.is_empty() => {
                        format!("{name} waits for the new {p}: it may be built for it")
                    }
                    Some(p) => format!("{name} waits for the new {p} ({dependency})"),
                    None => format!("{name} needs {dependency}, which the repos do not have yet"),
                });
            }
            Notice::Blocked {
                name,
                new,
                dependency,
                required_by,
            } => {
                let old = installed.get(name).cloned().unwrap_or_default();
                // The blocker has an AUR update: both go in after its build.
                let paired = steps
                    .iter()
                    .filter(|s| crate::aur::is_aur(s))
                    .any(|s| s.changes.iter().any(|c| &c.name == required_by));
                blocked.push([
                    field(name, th.removing),
                    field(old.clone(), th.old_version),
                    field("→", th.arrow),
                    version_field(&old, new),
                    field(if paired { "with AUR" } else { "held" }, th.arrow),
                    blank(),
                ]);
                blocked_foot.push(if paired {
                    format!(
                        "{name} {new} needs the new {required_by} (AUR): \
                         upgraded together after {required_by} is built"
                    )
                } else {
                    format!("{name} {new} would break {required_by}, which needs {dependency}")
                });
            }
            Notice::UpToDate { .. } => {}
            Notice::Other(w) => others.push(w),
        }
    }
    if !blocked.is_empty() {
        let n = blocked_foot.len();
        blocks.push(Block {
            title: header(
                th.removing,
                "Blocked",
                "(would break other packages · held back, the rest is upgraded)",
            ),
            rows: blocked,
            foot: blocked_foot
                .into_iter()
                .chain((n > 0).then(|| {
                    "usually fixed within a day or two, when the other package catches up"
                        .to_string()
                }))
                .collect(),
        });
    }
    for (rows, paint, title, note) in [
        (
            kept,
            th.newer,
            "Warning",
            "(repo version < installed version · not upgraded, -Suu would downgrade)",
        ),
        (
            skipped,
            th.skipped,
            "Skipped",
            "(already up to date, --needed)",
        ),
        (
            held,
            th.held,
            "Held back",
            "(IgnorePkg / IgnoreGroup / --ignore)",
        ),
    ] {
        if !rows.is_empty() {
            blocks.push(Block {
                title: header(paint, title, note),
                rows,
                foot: vec![],
            });
        }
    }

    // One width per column across all sections.
    let mut widths = [0usize; COLS];
    for row in blocks.iter().flat_map(|b| &b.rows) {
        for (w, f) in widths.iter_mut().zip(row) {
            *w = (*w).max(console::measure_text_width(&f.text));
        }
    }
    for b in &blocks {
        println!("\n{}", b.title);
        for row in &b.rows {
            let mut line = String::new();
            for (i, f) in row.iter().enumerate() {
                if widths[i] == 0 {
                    continue;
                }
                let pad = " ".repeat(widths[i] - console::measure_text_width(&f.text));
                let text = match f.paint {
                    Some(p) => p.paint(&f.text, f.bold),
                    None => f.text.clone(),
                };
                line.push_str("  ");
                if i == SIZE_COL {
                    line.push_str(&pad);
                    line.push_str(&text);
                } else {
                    line.push_str(&text);
                    line.push_str(&pad);
                }
            }
            println!(" {}", line.trim_start().trim_end());
        }
        for f in &b.foot {
            println!(" {}", console::style(f).dim());
        }
    }

    if !others.is_empty() {
        println!();
        for w in others {
            warn(w);
        }
    }
}

pub fn print_total(steps: &[Step]) {
    let all: Vec<&Change> = steps.iter().flat_map(|s| &s.changes).collect();
    // One summary line.
    let mut parts = Vec::new();
    for (a, word) in [
        (Action::Install, "install"),
        (Action::Upgrade, "upgrade"),
        (Action::Downgrade, "downgrade"),
        (Action::Reinstall, "reinstall"),
        (Action::Remove, "remove"),
    ] {
        let n = all.iter().filter(|c| c.action == a).count();
        if n > 0 {
            parts.push(format!("{} {word}", style(n).bold()));
        }
    }
    let download: u64 = all
        .iter()
        .filter(|c| c.needs_download())
        .map(|c| c.dl_size)
        .sum();
    let cached = all.iter().filter(|c| c.url.is_some() && c.cached).count();
    let mut dl = format!("{} to download", style(bytes(download)).bold());
    if cached > 0 {
        dl.push_str(&format!(" {}", style(format!("({cached} cached)")).dim()));
    }
    let dot = style("·").dim();
    let mut line = format!("\n{}  {}", style("Total").bold(), parts.join(", "));
    if download > 0 || cached > 0 {
        line.push_str(&format!(" {dot} {dl}"));
    }
    line.push_str(&format!(
        " {dot} {} disk",
        style(signed_bytes(disk_delta(steps))).bold()
    ));
    println!("{line}");
}

pub fn disk_delta(steps: &[Step]) -> i64 {
    steps
        .iter()
        .flat_map(|s| &s.changes)
        .map(|c| match c.action {
            Action::Remove => -(c.isize_old as i64),
            _ => c.isize_new as i64 - c.isize_old as i64,
        })
        .sum()
}

pub fn confirm(question: &str) -> io::Result<bool> {
    print!("\n{} {} ", style(question).bold(), style("[Y/n]").dim());
    io::stdout().flush()?;
    let mut line = String::new();
    io::stdin().lock().read_line(&mut line)?;
    let a = line.trim().to_lowercase();
    Ok(a.is_empty() || a == "y" || a == "yes")
}

/// A question whose safe answer is no: Enter means no.
pub fn confirm_no(question: &str) -> io::Result<bool> {
    print!("\n{} {} ", style(question).bold(), style("[y/N]").dim());
    io::stdout().flush()?;
    let mut line = String::new();
    io::stdin().lock().read_line(&mut line)?;
    let a = line.trim().to_lowercase();
    Ok(a == "y" || a == "yes")
}

pub fn print_summary(elapsed: Duration, downloaded: u64, steps: &[Step]) {
    let count = |a: Action| {
        steps
            .iter()
            .flat_map(|s| &s.changes)
            .filter(|c| c.action == a)
            .count()
    };
    let mut parts = Vec::new();
    for (a, word) in [
        (Action::Install, "installed"),
        (Action::Upgrade, "upgraded"),
        (Action::Downgrade, "downgraded"),
        (Action::Reinstall, "reinstalled"),
        (Action::Remove, "removed"),
    ] {
        let n = count(a);
        if n > 0 {
            parts.push(format!("{n} {word}"));
        }
    }
    let dot = style("·").dim();
    println!(
        "\n{} {} {dot} {} {dot} downloaded {} {dot} disk {}",
        style("✔").green().bold(),
        style(format!(
            "Finished successfully in {:.1}s",
            elapsed.as_secs_f64()
        ))
        .green()
        .bold(),
        parts.join(", "),
        style(bytes(downloaded)).bold(),
        style(signed_bytes(disk_delta(steps))).bold(),
    );
}

/// The user's own tools among the changes (`my_repos`, `my_packages`):
/// `name old → new`, or `name new (new)` for a new install.
pub fn my_tools(steps: &[Step], repos: &[String], packages: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for c in steps.iter().flat_map(|s| &s.changes) {
        let mine = repos.contains(&c.repo) || packages.contains(&c.name);
        if !mine
            || !matches!(
                c.action,
                Action::Upgrade | Action::Install | Action::Downgrade
            )
        {
            continue;
        }
        let new = c.new_version.as_deref().unwrap_or("?");
        let item = match (&c.action, c.old_version.as_deref()) {
            (Action::Install, _) | (_, None) => format!("{} {new} (new)", c.name),
            (_, Some(old)) => format!("{} {old} → {new}", c.name),
        };
        if !out.contains(&item) {
            out.push(item);
        }
    }
    out
}

/// `:: Your tools: pala 0.4.11 → 0.4.12 · virshadmin 1.2 → 1.3` after a run.
pub fn print_my_tools(steps: &[Step]) {
    let s = crate::settings::settings();
    let tools = my_tools(steps, &s.my_repos, &s.my_packages);
    if tools.is_empty() {
        return;
    }
    let line = format!(
        "{} {} {}",
        style("::").blue().bold(),
        style("Your tools:").bold(),
        style(tools.join(" · ")).cyan()
    );
    println!("{line}");
    crate::txlog::line(&line);
}

/// Terminal width (80 when it is not a terminal).
pub fn width() -> usize {
    let (_, w) = console::Term::stdout().size();
    if w == 0 { 80 } else { w as usize }
}

/// Lines of at most `width` columns, broken between words (a word longer
/// than a line is cut). Leading spaces of the text are kept on each line.
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(20);
    let indent: String = text.chars().take_while(|c| *c == ' ').collect();
    let mut out = Vec::new();
    let mut cur = String::new();
    for word in text.split_whitespace() {
        let mut word = word.to_string();
        loop {
            let len = console::measure_text_width(&cur);
            let wl = console::measure_text_width(&word);
            if cur.is_empty() {
                cur = format!("{indent}{word}");
                word.clear();
            } else if len + 1 + wl <= width {
                cur.push(' ');
                cur.push_str(&word);
                word.clear();
            } else {
                out.push(std::mem::take(&mut cur));
                continue;
            }
            // A single word wider than the line: cut it.
            while console::measure_text_width(&cur) > width {
                let cut: String = cur.chars().take(width).collect();
                cur = cur.chars().skip(width).collect();
                out.push(cut);
            }
            break;
        }
    }
    if !cur.is_empty() || out.is_empty() {
        out.push(cur);
    }
    out
}

/// Print above a progress bar, or plainly when the bar is hidden
/// (not a terminal): a hidden bar would swallow the line.
pub fn line(pb: &ProgressBar, text: impl AsRef<str>) {
    crate::txlog::line(text.as_ref());
    if pb.is_hidden() {
        println!("{}", text.as_ref());
    } else {
        pb.println(text);
    }
}

pub fn mline(mp: &indicatif::MultiProgress, text: impl AsRef<str>) {
    crate::txlog::line(text.as_ref());
    if mp.is_hidden() {
        println!("{}", text.as_ref());
    } else {
        let _ = mp.println(text);
    }
}

pub fn warn(msg: impl std::fmt::Display) {
    crate::txlog::line(format!("warning: {msg}"));
    eprintln!("{} {msg}", style("warning:").yellow().bold());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wraps_at_words() {
        let t =
            "Restart Plasma after the update so the blur effect loads, LightlyShaders users too";
        let w = wrap(t, 30);
        assert!(w.iter().all(|l| l.chars().count() <= 30), "{w:?}");
        assert_eq!(w.join(" "), t);
        assert_eq!(
            wrap("  indented note here and more", 20),
            ["  indented note here", "  and more"]
        );
        assert_eq!(wrap("short", 40), ["short"]);
        assert!(wrap(&"x".repeat(50), 20).iter().all(|l| l.len() <= 20));
    }

    #[test]
    fn names_your_tools() {
        let c = |name: &str, action, old: Option<&str>, new: Option<&str>, repo: &str| Change {
            name: name.into(),
            action,
            old_version: old.map(String::from),
            new_version: new.map(String::from),
            repo: repo.into(),
            dl_size: 0,
            url: None,
            cached: false,
            isize_old: 0,
            isize_new: 0,
        };
        let steps = vec![Step {
            op: vec!["-Su".into()],
            targets: vec![],
            changes: vec![
                c(
                    "pala",
                    Action::Upgrade,
                    Some("0.4.11-1"),
                    Some("0.4.12-1"),
                    "frostlion",
                ),
                c("mesa", Action::Upgrade, Some("1"), Some("2"), "extra"),
                c("virshadmin", Action::Install, None, Some("1.3-1"), "aur"),
                c("oldtool", Action::Remove, Some("1"), None, "frostlion"),
            ],
            notices: vec![],
        }];
        let repos = vec!["frostlion".to_string()];
        assert_eq!(
            my_tools(&steps, &repos, &["virshadmin".into()]),
            ["pala 0.4.11-1 → 0.4.12-1", "virshadmin 1.3-1 (new)"]
        );
        assert!(my_tools(&steps, &[], &[]).is_empty());
    }

    #[test]
    fn install_lines() {
        console::set_colors_enabled(false);
        assert_eq!(
            install_line("upgrading", "libffi", Some("3.8.2-1.1"), Some("3.8.3-1.1")),
            "Upgrading:    libffi (3.8.3-1.1) over (3.8.2-1.1)"
        );
        assert_eq!(
            install_line("installing", "neovim", None, Some("0.11.0-1")),
            "Installing:   neovim (0.11.0-1)"
        );
        assert_eq!(
            install_line("removing", "oldlib", Some("1.0-1"), None),
            "Removing:     oldlib (1.0-1)"
        );
        assert_eq!(
            install_line("reinstalling", "mesa", Some("25.1-1"), Some("25.1-1")),
            "Reinstalling: mesa (25.1-1)"
        );
    }

    #[test]
    fn marks_changed_version_part() {
        let mark = |o: &str, n: &str| n[diff_start(o, n)..].to_string();
        assert_eq!(mark("9.2.3", "9.2.4"), "4");
        assert_eq!(mark("9.1.17", "9.1.18"), "18");
        assert_eq!(mark("3.5.9-1~deb13u1", "3.5.10-1~deb13u1"), "10-1~deb13u1");
        assert_eq!(mark("3.18-9", "3.18-10"), "10");
        assert_eq!(mark("0.2.0-3.1", "0.2.0-4.1"), "4.1");
        assert_eq!(mark("1:2.0-1", "2:1.0-1"), "2:1.0-1");
        assert_eq!(mark("1.0", "1.0"), "");
        assert_eq!(mark("1.0", "1.0.1"), "1");
        assert_eq!(
            mark("3.34.1.r265.g0734c74-1", "latest-commit"),
            "latest-commit"
        );
    }
}
