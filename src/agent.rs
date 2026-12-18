//! Answers questions with Claude, through the Claude Code already installed and
//! signed in on this PC: no key to manage. It can search the web and nothing
//! else: no file, no command, none of the user's own settings or servers.

use std::io::{ErrorKind, Write};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use anyhow::{Context as _, bail};
use serde_json::Value;

const MODEL: &str = "claude-opus-5-5";
pub const MODEL_LABEL: &str = "Claude Opus 5.5";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Claude Code is missing or signed out: `command` is what the user runs.
#[derive(Debug)]
pub struct SignInRequired {
    pub help: &'static str,
    pub command: &'static str,
}

impl std::fmt::Display for SignInRequired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.help)
    }
}

impl std::error::Error for SignInRequired {}

#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub title: String,
    pub url: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Reply {
    pub text: String,
    pub sources: Vec<Source>,
}

/// Claude Code keeps the conversation; this is its id, for follow-up questions.
#[derive(Clone, Default)]
pub struct Conversation {
    session: Option<String>,
}

impl Conversation {
    pub fn clear(&mut self) {
        self.session = None;
    }

    /// Blocking: run it off the UI thread.
    pub fn ask(&mut self, question: &str) -> anyhow::Result<Reply> {
        // An empty folder of our own: conversations are filed by folder.
        let folder = std::env::temp_dir().join("murmure-claude");
        std::fs::create_dir_all(&folder).context("dossier temporaire")?;

        let mut command = Command::new(program());
        command
            .args(["-p", "--output-format", "json", "--model", MODEL, "--effort", "low"])
            .args(["--tools", "WebSearch", "--allowedTools", "WebSearch"])
            .args(["--strict-mcp-config", "--setting-sources", "", "--disable-slash-commands"])
            .args(["--system-prompt", &system_prompt()])
            .current_dir(folder)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW);
        if let Some(session) = &self.session {
            command.args(["--resume", session]);
        }
        let mut child = match command.spawn() {
            Err(err) if err.kind() == ErrorKind::NotFound => bail!(SignInRequired {
                help: "Murmure pose tes questions à travers Claude Code, qui n'est pas installé sur ce PC. \
                       Lance cette commande dans PowerShell, puis connecte-toi avec `claude auth login`.",
                command: "irm https://claude.ai/install.ps1 | iex",
            }),
            other => other.context("Claude Code ne démarre pas")?,
        };
        // The question goes through stdin: a command line is visible to other programs.
        child.stdin.take().context("entrée de Claude Code")?.write_all(question.as_bytes())?;
        let output = child.wait_with_output()?;

        let Ok(answer) = serde_json::from_slice::<Value>(&output.stdout) else {
            let error = String::from_utf8_lossy(&output.stderr);
            bail!("Claude Code n'a pas répondu : {}", error.trim().lines().last().unwrap_or("aucun message"));
        };
        let text = answer["result"].as_str().unwrap_or_default();
        if answer["is_error"].as_bool().unwrap_or(true) {
            if text.contains("/login") || answer["api_error_status"] == 401 {
                bail!(SignInRequired {
                    help: "Claude Code n'est pas connecté sur ce PC. Lance cette commande dans un terminal, \
                           connecte-toi dans le navigateur, puis réessaie.",
                    command: "claude auth login",
                });
            }
            bail!("Claude Code : {}", if text.is_empty() { "erreur inconnue" } else { text });
        }
        self.session = answer["session_id"].as_str().map(String::from);
        Ok(split_sources(text))
    }
}

/// `claude` from the PATH, or from where its installer puts it.
fn program() -> PathBuf {
    let installed = std::env::var_os("USERPROFILE").map(|home| PathBuf::from(home).join(".local/bin/claude.exe"));
    installed.filter(|path| path.is_file()).unwrap_or_else(|| "claude".into())
}

fn system_prompt() -> String {
    format!(
        "Tu es Murmure, un assistant vocal qui vit dans une petite barre flottante sur le bureau Windows. \
         L'utilisateur te parle à voix haute : sa question peut contenir des fautes de transcription, \
         devine l'intention. Réponds dans la langue de la question, en texte brut sans Markdown, \
         en 2 à 5 phrases courtes, l'information utile d'abord. Utilise la recherche web pour tout fait \
         récent, prix, actualité ou information vérifiable. Après une recherche, termine par une ligne \
         « Sources: » puis un lien Markdown par ligne, et ne cite pas les sources ailleurs. Nous sommes le {}.",
        today()
    )
}

fn today() -> String {
    // Days since the Unix epoch -> civil date (Howard Hinnant's algorithm).
    let secs =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Takes the final list of links out of the text: the panel shows it as buttons.
fn split_sources(answer: &str) -> Reply {
    let mut sources: Vec<Source> = Vec::new();
    let mut text = answer.trim();
    if let Some(at) = text.rfind("\nSources") {
        for line in text[at..].lines() {
            let link = line.split_once('[').and_then(|(_, rest)| rest.split_once("](http"));
            let Some((title, rest)) = link else { continue };
            let url = format!("http{}", rest.trim_end().strip_suffix(')').unwrap_or(rest));
            if !sources.iter().any(|s| s.url == url) {
                sources.push(Source { title: title.to_string(), url });
            }
        }
        if !sources.is_empty() {
            text = text[..at].trim_end();
        }
    }
    Reply { text: text.to_string(), sources }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sources_leave_the_text() {
        let reply = split_sources(
            "Il fait doux.\n\nSources:\n- [Ouest-France – Météo [Lyon]](https://a.fr/x)\n- [Doublon](https://a.fr/x)\n- [B](https://b.fr/y_(z))",
        );
        assert_eq!(reply.text, "Il fait doux.");
        let urls: Vec<_> = reply.sources.iter().map(|s| s.url.as_str()).collect();
        assert_eq!(urls, ["https://a.fr/x", "https://b.fr/y_(z)"]);
    }

    #[test]
    fn a_text_without_links_is_left_alone() {
        let text = "Trois choses.\nSources d'énergie : le vent.";
        assert_eq!(split_sources(text), Reply { text: text.into(), sources: vec![] });
    }
}
