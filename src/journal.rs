//! What the Diagnostic page shows: messages, and how the last dictation went.
//! Kept in memory only: closing Notchvox forgets it. Messages never contain what
//! was said; the last dictation does, for the user's eyes.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::i18n::decimal;
use crate::t;
use windows::Win32::System::SystemInformation::GetLocalTime;

const KEPT: usize = 300;

static LINES: Mutex<VecDeque<(String, String)>> = Mutex::new(VecDeque::new());
static LAST: Mutex<Option<Dictation>> = Mutex::new(None);
static MICROPHONE: Mutex<Option<(String, u32)>> = Mutex::new(None);
static KEEP_SOUND: AtomicBool = AtomicBool::new(false);

/// One recording, from the key press to the paste.
#[derive(Clone, Debug, Default)]
pub struct Dictation {
    pub at: String,
    pub question: bool,
    pub microphone: String,
    /// Who transcribed.
    pub by: String,
    /// The app it was written in.
    pub app: String,
    /// Before the first sound.
    pub opening: Duration,
    pub sound: Duration,
    pub transcription: Duration,
    /// Zero when the text needed no cleanup.
    pub cleanup: Duration,
    pub paste: Duration,
    pub heard: String,
    pub written: String,
    /// What went wrong, if anything did.
    pub problem: Option<String>,
}

impl Dictation {
    /// What the user waited for, speech left out.
    pub fn steps(&self) -> [(&'static str, Duration); 4] {
        [
            (t!("menu.microphone"), self.opening),
            (t!("bar.transcribing"), self.transcription),
            (t!("step.cleanup"), self.cleanup),
            (t!("step.paste"), self.paste),
        ]
    }

    /// One line without a word of what was said.
    pub fn summary(&self) -> String {
        let steps: Vec<String> = self
            .steps()
            .iter()
            .filter(|(_, time)| !time.is_zero())
            .map(|(name, time)| format!("{} {}", name.to_lowercase(), seconds(*time)))
            .collect();
        let (sound, by, steps) = (seconds(self.sound), &self.by, steps.join(", "));
        let line = if self.question {
            t!("journal.question", sound = sound, by = by, steps = steps)
        } else {
            t!("journal.dictation", sound = sound, by = by, steps = steps)
        };
        match &self.problem {
            Some(problem) => line + &t!("journal.problem", error = problem),
            None => line,
        }
    }
}

/// « 1,2 s »
pub fn seconds(time: Duration) -> String {
    decimal(format!("{:.1} s", time.as_secs_f32()))
}

pub fn now() -> String {
    // SAFETY: no precondition, returns a plain structure.
    let t = unsafe { GetLocalTime() };
    format!("{:02}:{:02}:{:02}", t.wHour, t.wMinute, t.wSecond)
}

/// In the terminal, and on the Diagnostic page.
pub fn note(text: impl Into<String>) {
    let text = text.into();
    eprintln!("notchvox: {text}");
    let mut lines = LINES.lock().unwrap();
    if lines.len() == KEPT {
        lines.pop_front();
    }
    lines.push_back((now(), text));
}

/// Oldest first, with their time.
pub fn lines() -> Vec<(String, String)> {
    LINES.lock().unwrap().iter().cloned().collect()
}

pub fn clear() {
    LINES.lock().unwrap().clear();
    *LAST.lock().unwrap() = None;
}

pub fn finished(dictation: Dictation) {
    note(dictation.summary());
    *LAST.lock().unwrap() = Some(dictation);
}

pub fn last() -> Option<Dictation> {
    LAST.lock().unwrap().clone()
}

/// The microphone that really opened, and its rate.
pub fn opened(name: &str, rate: u32) {
    *MICROPHONE.lock().unwrap() = Some((name.to_string(), rate));
}

pub fn microphone() -> Option<(String, u32)> {
    MICROPHONE.lock().unwrap().clone()
}

/// Off unless asked for: nothing said is written to disk otherwise.
pub fn keeps_sound() -> bool {
    KEEP_SOUND.load(Ordering::Relaxed)
}

pub fn keep_sound(keep: bool) {
    KEEP_SOUND.store(keep, Ordering::Relaxed);
}

pub fn sound_file() -> PathBuf {
    std::env::temp_dir().join("notchvox-dernier-son.wav")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_summary_tells_times_but_no_words() {
        let dictation = Dictation {
            by: "OpenAI".into(),
            opening: Duration::from_millis(1_130),
            sound: Duration::from_millis(3_400),
            transcription: Duration::from_millis(900),
            paste: Duration::from_millis(60),
            heard: "secret".into(),
            written: "Secret.".into(),
            ..Dictation::default()
        };
        assert_eq!(dictation.summary(), "dictée de 3,4 s par OpenAI (micro 1,1 s, transcription 0,9 s, collage 0,1 s)");
    }
}
