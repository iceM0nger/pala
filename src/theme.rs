//! Colors, configurable in pala.conf.
//!
//! Files read in order, later ones override earlier ones:
//!   /etc/pala.conf
//!   ~/.config/pala/pala.conf   (the invoking user's, also under sudo)
//!   $PALA_CONF
//!
//! ```ini
//! [colors]
//! name        = #3355ff
//! new_version = dark_green
//! size        = 213
//! ```
//! A color is a name (red, dark_red, bright_blue, grey, ...), `#rrggbb`,
//! a 0-255 palette number, or `none` for the terminal's default.
use comfy_table::Color;
use std::path::PathBuf;
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Paint {
    Default,
    Color(Color),
}

#[derive(Debug, Clone)]
pub struct Theme {
    // Package table columns.
    pub name: Paint,
    pub old_version: Paint,
    pub arrow: Paint,
    pub new_version: Paint,
    /// The part of the new version that changed.
    pub version_diff: Paint,
    pub repo: Paint,
    pub size: Paint,
    // Section titles.
    pub installing: Paint,
    pub upgrading: Paint,
    pub downgrading: Paint,
    pub reinstalling: Paint,
    pub removing: Paint,
    pub newer: Paint,
    pub held: Paint,
    pub skipped: Paint,
    // Reinstalling rows.
    pub reinstall_name: Paint,
    pub reinstall_repo: Paint,
    // Progress bars.
    pub frame: Paint,
    pub bar: Paint,
    pub bar_empty: Paint,
    pub percent: Paint,
}

const fn rgb(r: u8, g: u8, b: u8) -> Paint {
    Paint::Color(Color::Rgb { r, g, b })
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            name: rgb(0x33, 0x55, 0xff),        // blue
            old_version: rgb(0xe5, 0xc0, 0x7b), // yellow
            arrow: Paint::Color(Color::DarkGrey),
            new_version: rgb(0x1e, 0x8c, 0x1e),  // dark green
            version_diff: rgb(0xe0, 0x4b, 0x4b), // red: what changed
            repo: rgb(0xa0, 0x40, 0xf0),         // purple
            size: rgb(0xff, 0x66, 0xd9),         // pink
            installing: Paint::Color(Color::Green),
            upgrading: Paint::Color(Color::Cyan),
            downgrading: Paint::Color(Color::Magenta),
            reinstalling: Paint::Color(Color::Blue),
            removing: Paint::Color(Color::Red),
            newer: Paint::Color(Color::Yellow),
            held: Paint::Color(Color::Yellow),
            skipped: Paint::Color(Color::DarkGrey),
            reinstall_name: Paint::Color(Color::Red),
            reinstall_repo: Paint::Color(Color::Red),
            frame: rgb(0x8a, 0xb4, 0x3c),            // yellow-green box
            bar: Paint::Color(Color::AnsiValue(37)), // teal
            bar_empty: Paint::Color(Color::AnsiValue(160)), // red: what is left
            percent: Paint::Color(Color::AnsiValue(110)), // light blue
        }
    }
}

static THEME: OnceLock<Theme> = OnceLock::new();

pub fn theme() -> &'static Theme {
    THEME.get_or_init(|| {
        let mut t = Theme::default();
        for path in config_paths() {
            if let Ok(text) = std::fs::read_to_string(&path) {
                for warning in t.apply(&text) {
                    crate::ui::warn(format!("{}: {warning}", path.display()));
                }
            }
        }
        t
    })
}

pub fn config_paths() -> Vec<PathBuf> {
    let mut paths = vec![PathBuf::from("/etc/pala.conf")];
    if let Some(home) = user_home() {
        paths.push(home.join(".config/pala/pala.conf"));
    }
    if let Some(p) = std::env::var_os("PALA_CONF") {
        paths.push(p.into());
    }
    paths
}

/// Home of the person who ran pala, even when it re-ran itself through sudo.
pub fn user_home() -> Option<PathBuf> {
    if let Ok(user) = std::env::var("SUDO_USER") {
        let passwd = std::fs::read_to_string("/etc/passwd").ok()?;
        return passwd
            .lines()
            .map(|l| l.split(':').collect::<Vec<_>>())
            .find(|f| f.first() == Some(&user.as_str()) && f.len() > 5)
            .map(|f| PathBuf::from(f[5]));
    }
    std::env::var_os("HOME").map(PathBuf::from)
}

impl Theme {
    /// Apply a pala.conf; returns warnings for anything it did not understand.
    pub fn apply(&mut self, text: &str) -> Vec<String> {
        let mut warnings = Vec::new();
        let mut section = String::new();
        for (n, raw) in text.lines().enumerate() {
            // Only whole-line comments: '#' is also how hex colors start.
            // A trailing "# note" after a value is ignored anyway, since
            // only the first word of the value is read.
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            if let Some(s) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                section = s.trim().to_lowercase();
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                warnings.push(format!("line {}: expected key = value", n + 1));
                continue;
            };
            if section != "colors" {
                continue; // other sections are for later options
            }
            let key = key.trim().to_lowercase().replace('-', "_");
            let value = value.split_whitespace().next().unwrap_or("");
            let Some(paint) = parse_color(value) else {
                warnings.push(format!("line {}: unknown color {value:?}", n + 1));
                continue;
            };
            let slot = match key.as_str() {
                "name" | "package" => &mut self.name,
                "old_version" => &mut self.old_version,
                "arrow" => &mut self.arrow,
                "new_version" | "version" => &mut self.new_version,
                "version_diff" | "diff" => &mut self.version_diff,
                "repo" | "repository" => &mut self.repo,
                "size" => &mut self.size,
                "installing" => &mut self.installing,
                "upgrading" => &mut self.upgrading,
                "downgrading" => &mut self.downgrading,
                "reinstalling" => &mut self.reinstalling,
                "removing" => &mut self.removing,
                "newer" | "warning" | "kept" => &mut self.newer,
                "held" | "held_back" => &mut self.held,
                "skipped" => &mut self.skipped,
                "reinstall_name" => &mut self.reinstall_name,
                "reinstall_repo" => &mut self.reinstall_repo,
                "frame" => &mut self.frame,
                "bar" => &mut self.bar,
                "bar_empty" => &mut self.bar_empty,
                "percent" => &mut self.percent,
                _ => {
                    warnings.push(format!("line {}: unknown color key {key:?}", n + 1));
                    continue;
                }
            };
            *slot = paint;
        }
        warnings
    }
}

pub fn parse_color(s: &str) -> Option<Paint> {
    let s = s.trim().trim_matches('"').to_lowercase().replace('-', "_");
    if let Some(hex) = s.strip_prefix('#') {
        if hex.len() != 6 {
            return None;
        }
        let v = u32::from_str_radix(hex, 16).ok()?;
        return Some(rgb((v >> 16) as u8, (v >> 8) as u8, v as u8));
    }
    if let Ok(n) = s.parse::<u8>() {
        return Some(Paint::Color(Color::AnsiValue(n)));
    }
    let c = match s.as_str() {
        "none" | "default" => return Some(Paint::Default),
        "black" => Color::Black,
        "red" | "bright_red" => Color::Red,
        "dark_red" => Color::DarkRed,
        "green" | "bright_green" => Color::Green,
        "dark_green" => Color::DarkGreen,
        "yellow" | "bright_yellow" => Color::Yellow,
        "dark_yellow" => Color::DarkYellow,
        "blue" | "bright_blue" => Color::Blue,
        "dark_blue" => Color::DarkBlue,
        "magenta" | "pink" | "bright_magenta" => Color::Magenta,
        "dark_magenta" | "purple" => Color::DarkMagenta,
        "cyan" | "bright_cyan" => Color::Cyan,
        "dark_cyan" => Color::DarkCyan,
        "white" => Color::White,
        "grey" | "gray" => Color::Grey,
        "dark_grey" | "dark_gray" => Color::DarkGrey,
        _ => return None,
    };
    Some(Paint::Color(c))
}

impl Paint {
    /// Color a table cell.
    pub fn cell(self, cell: comfy_table::Cell) -> comfy_table::Cell {
        match self {
            Paint::Default => cell,
            Paint::Color(c) => cell.fg(c),
        }
    }

    /// Color plain text (titles); respects NO_COLOR and non-tty output.
    pub fn paint(self, text: &str, bold: bool) -> String {
        if !console::colors_enabled() {
            return text.to_string();
        }
        let mut codes: Vec<String> = Vec::new();
        if bold {
            codes.push("1".into());
        }
        if let Paint::Color(c) = self {
            codes.push(match c {
                Color::Rgb { r, g, b } => format!("38;2;{r};{g};{b}"),
                Color::AnsiValue(n) => format!("38;5;{n}"),
                c => ansi_code(c).to_string(),
            });
        }
        if codes.is_empty() {
            return text.to_string();
        }
        format!("\x1b[{}m{text}\x1b[0m", codes.join(";"))
    }
}

impl Paint {
    /// The color as an indicatif/console template style ("cyan", "37", ...).
    /// Templates only know the 256-color palette, so #rrggbb is mapped to
    /// the nearest palette entry.
    pub fn dotted(self) -> String {
        match self {
            Paint::Default => "white".into(),
            Paint::Color(c) => match c {
                Color::AnsiValue(n) => n.to_string(),
                Color::Rgb { r, g, b } => rgb_to_256(r, g, b).to_string(),
                Color::Black => "black".into(),
                Color::DarkRed => "red".into(),
                Color::DarkGreen => "green".into(),
                Color::DarkYellow => "yellow".into(),
                Color::DarkBlue => "blue".into(),
                Color::DarkMagenta => "magenta".into(),
                Color::DarkCyan => "cyan".into(),
                Color::Grey => "white".into(),
                Color::DarkGrey => "8".into(),
                Color::Red => "9".into(),
                Color::Green => "10".into(),
                Color::Yellow => "11".into(),
                Color::Blue => "12".into(),
                Color::Magenta => "13".into(),
                Color::Cyan => "14".into(),
                Color::White => "15".into(),
                _ => "white".into(),
            },
        }
    }
}

fn rgb_to_256(r: u8, g: u8, b: u8) -> u8 {
    let level = |v: u8| ((v as u16 * 5 + 127) / 255) as u8;
    if r == g && g == b {
        if r < 8 {
            return 16;
        }
        if r > 248 {
            return 231;
        }
        return 232 + ((r as u16 - 8) * 24 / 241) as u8;
    }
    16 + 36 * level(r) + 6 * level(g) + level(b)
}

fn ansi_code(c: Color) -> u8 {
    match c {
        Color::Black => 30,
        Color::DarkRed => 31,
        Color::DarkGreen => 32,
        Color::DarkYellow => 33,
        Color::DarkBlue => 34,
        Color::DarkMagenta => 35,
        Color::DarkCyan => 36,
        Color::Grey => 37,
        Color::DarkGrey => 90,
        Color::Red => 91,
        Color::Green => 92,
        Color::Yellow => 93,
        Color::Blue => 94,
        Color::Magenta => 95,
        Color::Cyan => 96,
        Color::White => 97,
        _ => 39,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_conf() {
        let mut t = Theme::default();
        let w = t.apply(
            "# comment\n[options]\nfoo = bar\n[colors]\nname = #ff0000  # red\nsize=213\nrepo = purple\narrow = none\nbogus = red\nold_version = nope\n",
        );
        assert_eq!(t.name, rgb(255, 0, 0));
        assert_eq!(t.size, Paint::Color(Color::AnsiValue(213)));
        assert_eq!(t.repo, Paint::Color(Color::DarkMagenta));
        assert_eq!(t.arrow, Paint::Default);
        assert_eq!(w.len(), 2, "{w:?}");
    }
}
