//! The `[options]` section of pala.conf (same files as the colors).
//!
//! ```ini
//! [options]
//! aur_helper    = auto    # auto, paru, yay or none
//! flatpak       = yes     # Flatpak updates in -Syu and the notifier
//! news          = yes     # show new Arch News before -Syu
//! after_upgrade = yes     # .pacnew files, services to restart, reboot
//! remind_hours  = 3       # notifier: remind again after this long
//! terminal      = auto    # opened when the notification is clicked
//! ```
use std::sync::OnceLock;

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// None = no AUR updates; Some("auto") = first of paru, yay found.
    pub aur_helper: Option<String>,
    pub flatpak: bool,
    pub news: bool,
    pub after_upgrade: bool,
    pub remind_hours: u64,
    /// "auto" or a terminal command (`konsole`, `wezterm start --` ...).
    pub terminal: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            aur_helper: Some("auto".into()),
            flatpak: true,
            news: true,
            after_upgrade: true,
            remind_hours: 3,
            terminal: "auto".into(),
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
            let value = value.split_whitespace().next().unwrap_or("").to_lowercase();
            let bad = |w: &mut Vec<String>| {
                w.push(format!("line {}: bad value {value:?} for {key}", n + 1))
            };
            match key.as_str() {
                "aur_helper" => match value.as_str() {
                    "none" | "no" | "off" => self.aur_helper = None,
                    "auto" | "paru" | "yay" => self.aur_helper = Some(value.clone()),
                    _ => bad(&mut warnings),
                },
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
        assert_eq!(s.aur_helper.as_deref(), Some("yay"));
        assert!(!s.news);
        assert!(s.after_upgrade);
        assert_eq!(s.remind_hours, 6);
        assert_eq!(w.len(), 2, "{w:?}");
        s.apply("[options]\naur_helper = none\nterminal = wezterm start --  # mine\n");
        assert_eq!(s.aur_helper, None);
        assert_eq!(s.terminal, "wezterm start --");
    }
}
