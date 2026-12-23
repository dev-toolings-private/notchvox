//! Settings: `%APPDATA%\notchvox\config.toml` and `dictionary.txt` next to it.
//! `NOTCHVOX_CONFIG_DIR` moves the folder, `NOTCHVOX_SERVER` overrides the URL.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::t;
use serde::Deserialize;

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Who turns the voice into text: empty for the first cloud provider that has
    /// a key (see `cloud::PROVIDERS`), else our server; or one of their names; or
    /// `serveur`.
    pub provider: String,
    /// Language of the app, of `i18n::LANGUAGES`. Empty: the one of Windows.
    pub interface: String,
    /// Language spoken, for the cloud providers. Empty: they guess.
    pub language: String,
    /// The voice server, usually the local end of an SSH tunnel.
    pub server_url: String,
    /// Part of the microphone's name; empty to choose by itself (see `audio::choose`).
    pub microphone: String,
    /// Never close the microphone: dictation starts at once, but Windows shows
    /// it in use and a Bluetooth headset stays in its low quality call mode.
    pub keep_mic_open: bool,
    /// Seconds the microphone stays open after a recording: the next one starts at
    /// once. The same price as above, for that time.
    pub mic_stays_seconds: u64,
    /// Where the bar lives: `top` or `bottom`, welded to that edge of the screen;
    /// `pill`, a small dark pill in the middle above the taskbar; `floating`, anywhere;
    /// `hidden`, only there while it is used.
    pub bar: String,
    /// A short sound once the microphone listens.
    pub sounds: bool,
    /// Mouse button that dictates, of `mouse::BUTTONS`. Empty: none.
    pub mouse_button: String,
    /// Silence that ends a dictation started by a click. Longer lets the user
    /// think in the middle of a sentence.
    pub end_after_silence_ms: u64,
    /// What sends a dictated message: `click`, a button shown once it is written;
    /// `voice`, « envoie » said at the end; `direct`, as soon as it is written.
    pub send: String,
    /// Who answers the questions: an id of `agent::ASSISTANTS`, or empty for the
    /// first one that is there.
    pub assistant: String,
    /// Assistant -> its model, and how hard it thinks (`agent::EFFORTS`).
    pub models: BTreeMap<String, String>,
    pub efforts: BTreeMap<String, String>,
    /// Assistant -> `fast` or `ultrafast`, for the models that have it. It costs more.
    pub speeds: BTreeMap<String, String>,
    /// The model of Claude Code that looks through a project to prepare a task.
    pub brief_model: String,
    /// The model a prepared task is written for, of `brief_for::READERS`: the last one
    /// chosen, then the one for the agents of the other family.
    pub brief_for: Vec<String>,
    /// The language of what is prepared: `en`, or `task` for the one it was said in.
    pub brief_language: String,
    /// Prototype. How a spoken order is understood: `off`, no order at all, until the user
    /// turns them on; `model`, by a model of the provider when the few verbs known here are
    /// not enough, which gets the names of the controls in sight; `reflex`, those verbs only.
    pub control: String,
    /// May that model also get the texts and the drawings of the window in front, when names
    /// are not enough?
    pub control_sees: bool,
    /// Whether they may search the web.
    pub web: bool,
    /// Keep the conversations with the assistants on this PC. Else they are gone when
    /// Notchvox quits.
    pub keep_conversations: bool,
    /// Ask GitHub once a day whether a newer version is out.
    pub updates: bool,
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
            provider: String::new(),
            interface: String::new(),
            language: "fr".into(),
            server_url: "http://127.0.0.1:8765".into(),
            microphone: String::new(),
            keep_mic_open: false,
            mic_stays_seconds: 0,
            bar: "top".into(),
            sounds: true,
            mouse_button: String::new(),
            end_after_silence_ms: 1500,
            send: "click".into(),
            assistant: String::new(),
            models: BTreeMap::new(),
            efforts: BTreeMap::new(),
            speeds: BTreeMap::new(),
            brief_model: "claude-sonnet-5-5".into(),
            brief_for: vec!["opus".into(), "sol".into()],
            brief_language: "en".into(),
            control: "off".into(),
            control_sees: false,
            web: true,
            keep_conversations: true,
            updates: true,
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
    /// Are orders on? Not for a word unknown here: names on the screen may leave the PC.
    pub fn takes_orders(&self) -> bool {
        matches!(self.control.as_str(), "model" | "reflex")
    }

    /// The settings, and what to tell the user when the file cannot be used.
    pub fn load() -> (Self, Option<String>) {
        let path = dir().join("config.toml");
        let (mut config, problem) = match Self::read(&path) {
            Ok(config) => (config, None),
            Err(err) => (
                // A broken file may be the one that turned these off.
                Self { context_app: false, context_text: false, updates: false, ..Self::default() },
                Some(t!("config.ignored", error = err)),
            ),
        };
        if let Some(url) = std::env::var("NOTCHVOX_SERVER").ok().filter(|u| !u.trim().is_empty()) {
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

/// Remembers a choice made in the bar. Only that line changes: the rest of the
/// file, comments included, belongs to the user.
pub fn save(setting: &str, value: impl Into<toml::Value>) -> std::io::Result<()> {
    let path = dir().join("config.toml");
    let text = match std::fs::read_to_string(&path) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => return Err(err),
        text => text.unwrap_or_default(),
    };
    std::fs::create_dir_all(dir())?;
    std::fs::write(path, with_setting(&text, setting, value.into()))
}

fn with_setting(text: &str, setting: &str, value: toml::Value) -> String {
    let line = format!("{setting} = {value}");
    let is_setting = |l: &str| l.split_once('=').is_some_and(|(key, _)| key.trim() == setting);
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

/// The app was called Murmure until 0.1.0: the folder it kept (settings, dictionary,
/// conversations, places) takes the new name, once. Left alone when the new one is
/// already there, or when the folder is set by hand.
pub fn adopt_old_name() {
    if std::env::var_os("NOTCHVOX_CONFIG_DIR").is_some_and(|d| !d.is_empty()) {
        return;
    }
    let Some(home) = std::env::var_os("APPDATA").map(PathBuf::from) else { return };
    adopt(&home.join("murmure"), &home.join("notchvox"));
}

fn adopt(before: &Path, now: &Path) {
    if before.is_dir() && !now.exists() {
        // Still open in the old program: next time.
        let _ = std::fs::rename(before, now);
    }
}

pub fn dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("NOTCHVOX_CONFIG_DIR").filter(|d| !d.is_empty()) {
        return dir.into();
    }
    std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_default().join("notchvox")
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
    fn orders_wait_to_be_turned_on() {
        let takes = |text: &str| toml::from_str::<Config>(text).unwrap().takes_orders();
        assert!(!takes("") && !takes("control = \"off\"") && !takes("control = \"modle\""));
        assert!(takes("control = \"model\"") && takes("control = \"reflex\""));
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
        assert_eq!(read(&with_setting("", "microphone", name.into())).microphone, name);

        let text = "# mes réglages\nmicrophone = \"\"\npaste_delay_ms = 60\n\n[snippets]\nmicrophone = \"micro\"\n";
        let after = with_setting(text, "microphone", name.into());
        assert!(after.starts_with("# mes réglages\n"));
        let config = read(&after);
        assert_eq!((config.microphone.as_str(), config.paste_delay_ms), (name, 60));
        assert_eq!(config.snippets["microphone"], "micro");

        assert!(!read(&with_setting(&after, "context_text", false.into())).context_text);

        let only_snippets = with_setting("[snippets]\nmicrophone = \"micro\"\n", "microphone", name.into());
        assert_eq!(read(&only_snippets).microphone, name);
    }

    #[test]
    fn each_assistant_keeps_its_model() {
        let models = BTreeMap::from([("claude", "claude-opus-5-5"), ("groq", "openai/gpt-oss-20b")]);
        let text = with_setting("models = {}\n[snippets]\na = \"b\"\n", "models", toml::Value::from(models));
        let config: Config = toml::from_str(&text).unwrap();
        assert_eq!(config.models["groq"], "openai/gpt-oss-20b");
        assert_eq!((config.models.len(), config.snippets.len()), (2, 1));
    }

    #[test]
    fn the_folder_of_the_old_name_is_taken_over_once() {
        let home = std::env::temp_dir().join(format!("notchvox-adopt-{}", std::process::id()));
        let (before, now) = (home.join("murmure"), home.join("notchvox"));
        std::fs::create_dir_all(&before).unwrap();
        std::fs::write(before.join("config.toml"), "bar = \"pill\"\n").unwrap();
        adopt(&before, &now);
        assert!(!before.exists());
        assert_eq!(std::fs::read_to_string(now.join("config.toml")).unwrap(), "bar = \"pill\"\n");
        // A folder of the old name that comes back does not replace the new one.
        std::fs::create_dir_all(&before).unwrap();
        adopt(&before, &now);
        assert!(before.exists() && now.join("config.toml").exists());
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn snippets_are_a_table() {
        let config: Config = toml::from_str("[snippets]\nsig = \"Cordialement,\\nKev\"").unwrap();
        assert_eq!(config.snippets["sig"], "Cordialement,\nKev");
    }
}
