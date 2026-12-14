//! What the user chose, kept in a small JSON file.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::{json, Value};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    /// Registered Japanese stocks.
    Japan,
    /// The same, plus indices, US stocks and currencies.
    Mixed,
    /// The day's biggest gainers and losers on the Tokyo exchange.
    Movers,
    /// NHK's main headlines.
    News,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Speed {
    Slow,
    Normal,
    Fast,
}

impl Speed {
    /// LED columns to scroll per frame.
    pub fn dots_per_frame(self) -> f32 {
        match self {
            Speed::Slow => 0.5,
            Speed::Normal => 1.0,
            Speed::Fast => 2.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub mode: Mode,
    pub speed: Speed,
    pub fade: bool,
    pub transparent: bool,
    /// Securities codes such as 7203.
    pub japan: Vec<String>,
    /// Indices, US tickers and currency pairs, as typed.
    pub others: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        let list = |items: &[&str]| items.iter().map(|s| s.to_string()).collect();
        Settings {
            mode: Mode::Japan,
            speed: Speed::Normal,
            fade: false,
            transparent: false,
            japan: list(&["7203", "6758", "7974"]),
            others: list(&["日経平均", "ドル円", "AAPL"]),
        }
    }
}

/// Turns what was typed into one entry per line, space or comma.
pub fn parse_list(text: &str) -> Vec<String> {
    let halved: String = text
        .chars()
        .map(|c| match c {
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            '\u{3000}' | '、' => ' ',
            _ => c,
        })
        .collect();
    let mut out: Vec<String> = Vec::new();
    for word in halved.split(|c: char| c.is_whitespace() || c == ',') {
        let word = word.to_ascii_uppercase();
        if !word.is_empty() && !out.contains(&word) {
            out.push(word);
        }
    }
    out
}

pub fn default_path() -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_default();
    base.join("stock-ticker").join("settings.json")
}

impl Settings {
    pub fn load(path: &Path) -> Settings {
        let mut settings = Settings::default();
        let Ok(text) = fs::read_to_string(path) else {
            return settings;
        };
        let Ok(value) = serde_json::from_str::<Value>(&text) else {
            return settings;
        };
        settings.mode = match value["mode"].as_str() {
            Some("mixed") => Mode::Mixed,
            Some("movers") => Mode::Movers,
            Some("news") => Mode::News,
            _ => Mode::Japan,
        };
        settings.speed = match value["speed"].as_str() {
            Some("slow") => Speed::Slow,
            Some("fast") => Speed::Fast,
            _ => Speed::Normal,
        };
        settings.fade = value["fade"].as_bool().unwrap_or(false);
        settings.transparent = value["transparent"].as_bool().unwrap_or(false);
        let list = |key: &str| {
            value[key].as_array().map(|items| {
                items.iter().filter_map(|v| v.as_str().map(str::to_string)).collect::<Vec<_>>()
            })
        };
        if let Some(japan) = list("japan") {
            settings.japan = japan;
        }
        if let Some(others) = list("others") {
            settings.others = others;
        }
        settings
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        let value = json!({
            "mode": match self.mode { Mode::Japan => "japan", Mode::Mixed => "mixed", Mode::Movers => "movers", Mode::News => "news" },
            "speed": match self.speed { Speed::Slow => "slow", Speed::Normal => "normal", Speed::Fast => "fast" },
            "fade": self.fade,
            "transparent": self.transparent,
            "japan": self.japan,
            "others": self.others,
        });
        fs::write(path, format!("{value:#}\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_accepts_full_width_commas_and_duplicates() {
        assert_eq!(parse_list("７２０３、 6758,aapl\r\n7203　ドル円"), ["7203", "6758", "AAPL", "ドル円"]);
    }

    #[test]
    fn settings_survive_a_round_trip() {
        let path = std::env::temp_dir().join(format!("stock-ticker-test-{}.json", std::process::id()));
        let settings = Settings { mode: Mode::Movers, speed: Speed::Fast, fade: true, ..Settings::default() };
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path), settings);
        fs::remove_file(path).unwrap();
    }
}
