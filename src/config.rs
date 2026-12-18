//! Settings: `%APPDATA%\murmure\config.toml` and `dictionary.txt` next to it.
//! `MURMURE_CONFIG_DIR` moves the folder, `MURMURE_SERVER` overrides the URL.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// The voice server, usually the local end of an SSH tunnel.
    pub server_url: String,
    /// Part of the microphone's name; empty to choose by itself (see `audio::choose`).
    pub microphone: String,
    /// Never close the microphone: dictation starts at once, but Windows shows
    /// it in use and a Bluetooth headset stays in its low quality call mode.
    pub keep_mic_open: bool,
    /// Wait between writing the clipboard and Ctrl+V: Chromium reads it late.
    pub paste_delay_ms: u64,
    /// Wait between Ctrl+V and giving the previous clipboard back. Electron apps
    /// (Orca, Slack, VS Code) read it late, through another process.
    pub clipboard_restore_ms: u64,
    /// Send the focused app's name with a dictation.
    pub context_app: bool,
    /// Also send the window title and the text around the caret. The server
    /// shows them to a local LLM only, unless its owner allows more.
    pub context_text: bool,
    /// Apps whose title and text are never read.
    pub context_exclude: Vec<String>,
    /// Spoken trigger -> text typed in its place.
    pub snippets: BTreeMap<String, String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            server_url: "http://127.0.0.1:8765".into(),
            microphone: String::new(),
            keep_mic_open: false,
            paste_delay_ms: 40,
            clipboard_restore_ms: 500,
            context_app: true,
            context_text: true,
            // Password managers, and terminals because their scrollback often shows secrets.
            context_exclude: [
                "1password.exe",
                "bitwarden.exe",
                "dashlane.exe",
                "keepass.exe",
                "keepassxc.exe",
                "proton pass.exe",
                "alacritty.exe",
                "cmd.exe",
                "conhost.exe",
                "mintty.exe",
                "openconsole.exe",
                "powershell.exe",
                "putty.exe",
                "pwsh.exe",
                "wezterm-gui.exe",
                "windowsterminal.exe",
            ]
            .map(String::from)
            .to_vec(),
            snippets: BTreeMap::new(),
        }
    }
}

impl Config {
    /// The settings, and what to tell the user when the file cannot be used.
    pub fn load() -> (Self, Option<String>) {
        let path = dir().join("config.toml");
        let (mut config, problem) = match Self::read(&path) {
            Ok(config) => (config, None),
            Err(err) => (
                // A broken file may be the one that turned the context off.
                Self { context_app: false, context_text: false, ..Self::default() },
                Some(format!("config.toml est ignoré : {err}")),
            ),
        };
        if let Some(url) = std::env::var("MURMURE_SERVER").ok().filter(|u| !u.trim().is_empty()) {
            config.server_url = url.trim().into();
        }
        (config, problem)
    }

    fn read(path: &Path) -> Result<Self, String> {
        match std::fs::read_to_string(path) {
            Ok(text) => toml::from_str(&text).map_err(|err| err.message().to_string()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(err) => Err(err.to_string()),
        }
    }
}

/// Remembers the microphone picked in the bar. Only that line changes: the rest
/// of the file, comments included, belongs to the user.
pub fn save_microphone(name: &str) -> std::io::Result<()> {
    let path = dir().join("config.toml");
    let text = match std::fs::read_to_string(&path) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => return Err(err),
        text => text.unwrap_or_default(),
    };
    std::fs::create_dir_all(dir())?;
    std::fs::write(path, with_microphone(&text, name))
}

fn with_microphone(text: &str, name: &str) -> String {
    let line = format!("microphone = {}", toml::Value::from(name));
    let is_setting = |l: &str| l.split_once('=').is_some_and(|(key, _)| key.trim() == "microphone");
    // Settings live above the first table; below, the same word is a snippet.
    let mut above = true;
    let mut found = false;
    let mut lines: Vec<String> = Vec::new();
    for old in text.lines() {
        above = above && !old.trim_start().starts_with('[');
        let replace = above && !found && is_setting(old);
        found |= replace;
        lines.push(if replace { line.clone() } else { old.to_string() });
    }
    if !found {
        lines.insert(0, line);
    }
    lines.join("\n") + "\n"
}

pub fn dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("MURMURE_CONFIG_DIR").filter(|d| !d.is_empty()) {
        return dir.into();
    }
    std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_default().join("murmure")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_example_file_is_the_default() {
        let example = include_str!("../config.example.toml");
        assert_eq!(toml::from_str::<Config>(example).unwrap(), Config::default());
    }

    #[test]
    fn typos_are_reported_instead_of_ignored() {
        // `context_txt = false` silently ignored would leave the context on.
        assert!(toml::from_str::<Config>("context_txt = false").is_err());
    }

    #[test]
    fn picking_a_microphone_keeps_the_rest_of_the_file() {
        let read = |text: &str| toml::from_str::<Config>(text).unwrap();
        let name = "Microphone (Elgato \"Wave\" Go)";
        assert_eq!(read(&with_microphone("", name)).microphone, name);

        let text = "# mes réglages\nmicrophone = \"\"\npaste_delay_ms = 60\n\n[snippets]\nmicrophone = \"micro\"\n";
        let after = with_microphone(text, name);
        assert!(after.starts_with("# mes réglages\n"));
        let config = read(&after);
        assert_eq!((config.microphone.as_str(), config.paste_delay_ms), (name, 60));
        assert_eq!(config.snippets["microphone"], "micro");

        let only_snippets = with_microphone("[snippets]\nmicrophone = \"micro\"\n", name);
        assert_eq!(read(&only_snippets).microphone, name);
    }

    #[test]
    fn snippets_are_a_table() {
        let config: Config = toml::from_str("[snippets]\nsig = \"Cordialement,\\nKev\"").unwrap();
        assert_eq!(config.snippets["sig"], "Cordialement,\nKev");
    }
}
