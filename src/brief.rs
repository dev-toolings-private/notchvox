//! « Préparer »: a task said out loud becomes a short prompt for a coding agent, with the
//! files it is about, written for the model that gets it (`brief_for.rs`). Claude Code looks through the project first (`tools::scout`), so
//! that the agent does not spend its own context on it. Nothing leaves for the agent
//! before the user has read it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use crate::agent::Failure;
use crate::brief_for::{Facts, Reader};
use crate::config::Config;
use crate::orca::Agent;
use crate::place::{self, Folders};
use crate::t;
use crate::tools;
use crate::win::Hwnd;

/// Like the other instructions, it is not shown.
const PROMPT: &str = include_str!("brief_prompt.txt");
/// Said right after the request: among the other instructions, an answer now and then
/// followed the language of the request.
const IN_ENGLISH: &str = "Write every part in English, even though the request, the code or the texts of the app may be \
                          in another language: translate the request, its limits included. Keep only the names of \
                          the code, and the texts shown on screen, as they are.";
const SAME_LANGUAGE: &str = "Write what follows the names of the parts in the language of the request.";

/// Who gets it: whoever the user was with when speaking, wherever they went since.
#[derive(Clone, Default)]
pub struct Recipient {
    pub agent: Option<Agent>,
    pub app: Option<(Hwnd, String)>,
}

impl Recipient {
    pub fn name(&self) -> Option<String> {
        match &self.agent {
            Some(agent) => Some(agent.label()),
            None => self.app.as_ref().filter(|(app, _)| app.exists()).map(|(_, name)| name.clone()),
        }
    }
}

#[derive(Clone)]
pub enum Step {
    /// Finding out where the agent works.
    Finding,
    /// The user has to say which folder.
    Where,
    Looking(Instant),
    /// `Brief::text` can be read, corrected and handed over.
    Ready,
    Failed(Failure),
}

/// The last task prepared. In memory only, like a dictation.
pub struct Brief {
    pub task: String,
    pub to: Recipient,
    pub folder: Option<PathBuf>,
    /// Those to choose from.
    pub folders: Vec<PathBuf>,
    pub step: Step,
    pub text: String,
    /// The model it is written for.
    pub reader: &'static Reader,
    facts: Facts,
    /// What the user corrected for the other models, by `Reader::id`.
    corrected: HashMap<&'static str, String>,
    /// Changes with each search: a late answer belongs to an earlier one.
    pub number: u64,
    stop: Arc<AtomicBool>,
}

impl Brief {
    pub fn new(task: String, to: Recipient, reader: &'static Reader, number: u64) -> Self {
        Self {
            task,
            to,
            folder: None,
            folders: vec![],
            step: Step::Finding,
            text: String::new(),
            reader,
            facts: Facts::default(),
            corrected: HashMap::new(),
            number,
            stop: Arc::default(),
        }
    }

    /// The folder to look through, when there is no doubt and the user did not stop it.
    pub fn found(&mut self, folders: Folders) -> Option<PathBuf> {
        self.folders = folders.all;
        let waited = matches!(self.step, Step::Finding);
        self.step = Step::Where;
        folders.sure.filter(|_| waited)
    }

    /// A new search, in that folder. What it needs is for `write`, on another thread.
    pub fn search(&mut self, folder: PathBuf, number: u64) -> Arc<AtomicBool> {
        self.stop();
        if !self.folders.contains(&folder) {
            self.folders.insert(0, folder.clone());
        }
        (self.folder, self.number, self.step) = (Some(folder), number, Step::Looking(Instant::now()));
        self.stop = Arc::default();
        self.stop.clone()
    }

    /// Ends the search, if there is one. The user can start it again.
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if self.is_looking() {
            self.step = Step::Where;
        }
    }

    /// `false` for the answer of a search that was stopped or replaced.
    pub fn finish(&mut self, number: u64, result: anyhow::Result<Facts>) -> bool {
        if number != self.number || !matches!(self.step, Step::Looking(_)) {
            return false;
        }
        self.step = match result {
            Ok(facts) => {
                (self.text, self.facts) = (facts.write(self.reader), facts);
                self.corrected.clear();
                Step::Ready
            }
            Err(err) => Step::Failed(Failure { title: t!("brief.failed"), ..err.into() }),
        };
        true
    }

    /// Written for another model, from the same facts. What was corrected comes back with
    /// the model it was corrected for.
    pub fn write_for(&mut self, reader: &'static Reader) {
        if self.is_corrected() {
            self.corrected.insert(self.reader.id, std::mem::take(&mut self.text));
        }
        self.reader = reader;
        self.text = self.corrected.remove(reader.id).unwrap_or_else(|| self.facts.write(reader));
    }

    pub fn is_corrected(&self) -> bool {
        matches!(self.step, Step::Ready) && self.text != self.facts.write(self.reader)
    }

    pub fn is_looking(&self) -> bool {
        matches!(self.step, Step::Finding | Step::Looking(_))
    }
}

impl Drop for Brief {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Blocking, for ten seconds or more: run it off the UI thread.
pub fn write(task: &str, folder: &Path, config: &Config, stop: &AtomicBool) -> anyhow::Result<Facts> {
    if !place::is_a_project(folder) {
        anyhow::bail!(t!("brief.too_wide"));
    }
    let language = if config.brief_language == "task" { SAME_LANGUAGE } else { IN_ENGLISH };
    let request = format!("<request>\n{task}\n</request>\n\n{language}");
    let answer = tools::scout(folder, &config.brief_model, PROMPT, &request, stop)?;
    Ok(Facts::read(&answer))
}

/// « notchvox », for a folder.
pub fn project(folder: &Path) -> String {
    folder.file_name().unwrap_or(folder.as_os_str()).to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use anyhow::anyhow;

    use super::*;
    use crate::brief_for::READERS;

    fn said() -> Brief {
        Brief::new("Ajoute un bouton".into(), Recipient::default(), &READERS[0], 1)
    }

    fn looking() -> Brief {
        let mut brief = said();
        let folders = Folders { sure: Some("site".into()), all: vec!["site".into(), "api".into()], agent: None };
        assert_eq!(brief.found(folders), Some("site".into()));
        brief.search("site".into(), 2);
        brief
    }

    #[test]
    fn a_late_answer_changes_nothing() {
        let mut brief = looking();
        let first = brief.stop.clone();
        // Another folder: the first search ends, and its answer is not shown.
        brief.search("api".into(), 3);
        assert!(first.load(Ordering::Relaxed) && !brief.stop.load(Ordering::Relaxed));
        assert!(!brief.finish(2, Ok(Facts::read("Goal: site"))) && brief.is_looking());
        assert!(brief.finish(3, Ok(Facts::read("Goal: api"))));
        assert!(matches!(brief.step, Step::Ready) && brief.text == "<goal>\napi\n</goal>");
    }

    #[test]
    fn a_stopped_search_can_start_again() {
        let mut brief = looking();
        brief.stop();
        assert!(!brief.finish(2, Err(anyhow!("arrêté"))) && matches!(brief.step, Step::Where));
        brief.search("ailleurs".into(), 3);
        assert_eq!(brief.folders, ["ailleurs", "site", "api"].map(PathBuf::from));
        assert!(brief.finish(3, Err(anyhow!("panne"))) && matches!(brief.step, Step::Failed(_)));
    }

    #[test]
    fn stopped_before_the_folder_is_known_nothing_is_read() {
        let mut brief = said();
        brief.stop();
        assert_eq!(brief.found(Folders { sure: Some("site".into()), all: vec!["site".into()], agent: None }), None);
        assert!(matches!(brief.step, Step::Where) && brief.folders == [PathBuf::from("site")]);
    }

    #[test]
    fn another_model_keeps_what_was_corrected_for_the_first() {
        let mut brief = looking();
        brief.finish(2, Ok(Facts::read("Goal: a button")));
        let (opus, luna) = (&READERS[0], &READERS[6]);
        brief.text = "<goal>\na blue button\n</goal>".into();
        assert!(brief.is_corrected());
        brief.write_for(luna);
        assert!(brief.text.starts_with("## Goal\na button") && !brief.is_corrected());
        brief.write_for(opus);
        assert_eq!(brief.text, "<goal>\na blue button\n</goal>");
        // A new search starts afresh.
        brief.search("api".into(), 3);
        brief.finish(3, Ok(Facts::read("Goal: a link")));
        assert!(brief.text == "<goal>\na link\n</goal>" && !brief.is_corrected());
    }

    #[test]
    fn a_whole_disk_is_not_looked_through() {
        let stop = AtomicBool::new(false);
        assert!(write("Ajoute un bouton", Path::new(r"C:\"), &Config::default(), &stop).is_err());
        assert_eq!(project(Path::new(r"C:\lab\notchvox")), "notchvox");
        assert_eq!(project(Path::new(r"C:\")), r"C:\");
    }
}
