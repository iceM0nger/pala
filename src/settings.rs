//! The `[options]` section of pala.conf (same files as the colors).
//!
//! ```ini
//! [options]
//! aur           = yes     # AUR packages: install, -Syu updates, -Ss
//! flatpak       = yes     # Flatpak updates in -Syu and the notifier
//! news          = yes     # show new Arch News before -Syu
//! after_upgrade = yes     # .pacnew files, services to restart, reboot
//! remind_hours  = 3       # notifier: remind again after this long
//! cleanup       = yes     # after -Syu: orphans, unused Flatpaks, old cache
//! check         = yes     # AUR builds run the package's tests (check())
//! remove_makedeps = no    # remove build-only dependencies after AUR builds
//! cache_keep    = 1       # old versions of installed packages to keep
//! terminal      = auto    # opened when the notification is clicked
//! popup         = never   # show the run's whole output in a window:
//!                         # never, errors (only when it failed) or always
//! window_theme  = dark    # that window: dark, light or system
//! aur_check     = yes     # check AUR PKGBUILDs for malware before building
//! aur_forensic  = yes     # run aur-malware-check after AUR builds, if installed
//! my_repos      = frostlion  # updates from these repos are "your tools"
//! my_packages   =         # and these packages, from anywhere (AUR too)
//! ```
use std::sync::OnceLock;

/// When to open the run's log in a window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Popup {
    Never,
    Errors,
    Always,
}

/// Colors of the log window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WindowTheme {
    Dark,
    Light,
    /// Whatever the desktop's GTK settings say.
    System,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// AUR support (pala builds the packages itself).
    pub aur: bool,
    pub flatpak: bool,
    pub news: bool,
    pub after_upgrade: bool,
    pub remind_hours: u64,
    pub cleanup: bool,
    /// Run the test suite (`check()`) when building AUR packages. `no` builds
    /// with `makepkg --nocheck` and leaves out dependencies only the tests need.
    pub check: bool,
    /// Remove the build-only dependencies pala installed once the AUR
    /// packages are built (like paru's `--removemakedepends`).
    pub remove_makedeps: bool,
    pub cache_keep: usize,
    /// "auto" or a terminal command (`konsole`, `wezterm start --` ...).
    pub terminal: String,
    pub popup: Popup,
    pub window_theme: WindowTheme,
    /// Check PKGBUILDs for malware patterns before building (`aurscan`).
    pub aur_check: bool,
    /// Run aur-malware-check after AUR builds when it is installed.
    pub aur_forensic: bool,
    /// Repos whose packages are the user's own tools: named again after
    /// `-Syu` (`:: Your tools: pala 0.4.11 → 0.4.12`).
    pub my_repos: Vec<String>,
    /// Packages named there too, wherever they come from.
    pub my_packages: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            aur: true,
            flatpak: true,
            news: true,
            after_upgrade: true,
            remind_hours: 3,
            cleanup: true,
            check: true,
            remove_makedeps: false,
            cache_keep: 1,
            terminal: "auto".into(),
            popup: Popup::Never,
            window_theme: WindowTheme::Dark,
            aur_check: true,
            aur_forensic: true,
            my_repos: vec!["frostlion".into()],
            my_packages: Vec::new(),
        }
    }
}

static SETTINGS: OnceLock<Settings> = OnceLock::new();

pub fn settings() -> &'static Settings {
    SETTINGS.get_or_init(|| {
        let mut s = Settings::default();
        for path in crate::theme::config_paths() {
            if let Ok(text) = std::fs::read_to_string(&path) {
                for w in s.apply(&text) {
                    crate::ui::warn(format!("{}: {w}", path.display()));
                }
            }
        }
        s
    })
}

/// `a b, c` -> [a, b, c]
fn words(v: &str) -> Vec<String> {
    v.split([' ', ',', '\t'])
        .filter(|w| !w.is_empty())
        .map(String::from)
        .collect()
}

fn yes_no(v: &str) -> Option<bool> {
    match v {
        "yes" | "true" | "on" | "1" => Some(true),
        "no" | "false" | "off" | "0" => Some(false),
        _ => None,
    }
}

impl Settings {
    pub fn apply(&mut self, text: &str) -> Vec<String> {
        let mut warnings = Vec::new();
        let mut section = String::new();
        for (n, raw) in text.lines().enumerate() {
            let line = raw.trim();
            if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            if let Some(s) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                section = s.trim().to_lowercase();
                continue;
            }
            if section != "options" {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue; // the color parser reports this one
            };
            let key = key.trim().to_lowercase().replace('-', "_");
            if key == "terminal" {
                // keeps its words and case: "wezterm start --"
                let v = value.split(" #").next().unwrap_or("").trim();
                if v.is_empty() {
                    warnings.push(format!("line {}: empty terminal", n + 1));
                } else {
                    self.terminal = v.to_string();
                }
                continue;
            }
            if key == "my_repos" || key == "my_packages" {
                // a list: "frostlion, mine" (empty is fine)
                let v = words(value.split('#').next().unwrap_or(""));
                if key == "my_repos" {
                    self.my_repos = v;
                } else {
                    self.my_packages = v;
                }
                continue;
            }
            let value = value.split_whitespace().next().unwrap_or("").to_lowercase();
            let bad = |w: &mut Vec<String>| {
                w.push(format!("line {}: bad value {value:?} for {key}", n + 1))
            };
            match key.as_str() {
                "aur" => match yes_no(&value) {
                    Some(b) => self.aur = b,
                    None => bad(&mut warnings),
                },
                // Before 0.4 pala called paru or yay: `none` still turns the AUR off.
                "aur_helper" => self.aur = !matches!(value.as_str(), "none" | "no" | "off"),
                "flatpak" => match yes_no(&value) {
                    Some(b) => self.flatpak = b,
                    None => bad(&mut warnings),
                },
                "news" => match yes_no(&value) {
                    Some(b) => self.news = b,
                    None => bad(&mut warnings),
                },
                "after_upgrade" => match yes_no(&value) {
                    Some(b) => self.after_upgrade = b,
                    None => bad(&mut warnings),
                },
                "cleanup" => match yes_no(&value) {
                    Some(b) => self.cleanup = b,
                    None => bad(&mut warnings),
                },
                "check" => match yes_no(&value) {
                    Some(b) => self.check = b,
                    None => bad(&mut warnings),
                },
                "remove_makedeps" => match yes_no(&value) {
                    Some(b) => self.remove_makedeps = b,
                    None => bad(&mut warnings),
                },
                "popup" => match value.as_str() {
                    "never" | "no" | "off" => self.popup = Popup::Never,
                    "errors" | "error" | "failed" => self.popup = Popup::Errors,
                    "always" | "yes" | "on" => self.popup = Popup::Always,
                    _ => bad(&mut warnings),
                },
                "aur_check" => match yes_no(&value) {
                    Some(b) => self.aur_check = b,
                    None => bad(&mut warnings),
                },
                "aur_forensic" => match yes_no(&value) {
                    Some(b) => self.aur_forensic = b,
                    None => bad(&mut warnings),
                },
                "window_theme" => match value.as_str() {
                    "dark" => self.window_theme = WindowTheme::Dark,
                    "light" => self.window_theme = WindowTheme::Light,
                    "system" | "auto" => self.window_theme = WindowTheme::System,
                    _ => bad(&mut warnings),
                },
                "cache_keep" => match value.parse::<usize>() {
                    Ok(n) => self.cache_keep = n,
                    _ => bad(&mut warnings),
                },
                "remind_hours" => match value.parse::<u64>() {
                    Ok(h) if h > 0 => self.remind_hours = h,
                    _ => bad(&mut warnings),
                },
                _ => warnings.push(format!("line {}: unknown option {key:?}", n + 1)),
            }
        }
        warnings
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_options() {
        let mut s = Settings::default();
        let w = s.apply(
            "[colors]\nname = red\n[options]\naur_helper = yay\nnews = no\nremind_hours = 6\nbogus = 1\nafter_upgrade = maybe\n",
        );
        assert!(s.aur);
        assert!(!s.news);
        assert!(s.after_upgrade);
        assert_eq!(s.remind_hours, 6);
        assert_eq!(w.len(), 2, "{w:?}");
        s.apply("[options]\naur_helper = none\nterminal = wezterm start --  # mine\n");
        assert!(!s.aur);
        assert_eq!(s.terminal, "wezterm start --");
        assert_eq!(s.my_repos, ["frostlion"]);
        s.apply("[options]\nmy_repos = frostlion, mine\nmy_packages = virshadmin dlss5-vklayer\n");
        assert_eq!(s.my_repos, ["frostlion", "mine"]);
        assert_eq!(s.my_packages, ["virshadmin", "dlss5-vklayer"]);
    }

    #[test]
    fn parses_check_and_makedeps() {
        let mut s = Settings::default();
        assert!(s.check);
        assert!(!s.remove_makedeps);
        let w = s.apply("[options]\ncheck = no\nremove-makedeps = yes\n");
        assert!(w.is_empty(), "{w:?}");
        assert!(!s.check);
        assert!(s.remove_makedeps);
        let w = s.apply("[options]\ncheck = sometimes\n");
        assert_eq!(w.len(), 1, "{w:?}");
        assert_eq!(s.popup, Popup::Never);
        s.apply("[options]\npopup = always\n");
        assert_eq!(s.popup, Popup::Always);
        s.apply("[options]\npopup = errors\n");
        assert_eq!(s.popup, Popup::Errors);
        assert_eq!(s.window_theme, WindowTheme::Dark);
        s.apply("[options]\nwindow_theme = system\n");
        assert_eq!(s.window_theme, WindowTheme::System);
    }
}
