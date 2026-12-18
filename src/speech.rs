//! Speech-to-text with the recognizer built into Windows
//! (`Windows.Media.SpeechRecognition`): no model to download, no extra key.
//! Dictation needs "Online speech recognition" turned on in
//! Settings > Privacy & security > Speech.
//!
//! The recognizer lives on a dedicated MTA thread. The UI sends `Command`s and
//! polls `Event`s.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;

use windows::Foundation::TypedEventHandler;
use windows::Globalization::Language;
use windows::Media::SpeechRecognition::{
    SpeechContinuousRecognitionResultGeneratedEventArgs, SpeechContinuousRecognitionSession,
    SpeechRecognitionHypothesisGeneratedEventArgs, SpeechRecognitionResultStatus, SpeechRecognitionScenario,
    SpeechRecognitionTopicConstraint, SpeechRecognizer,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::core::HSTRING;

pub enum Command {
    Start,
    Stop,
}

pub enum Event {
    /// Text heard so far, including the current guess.
    Partial(String),
    /// Everything said between `Start` and `Stop`.
    Final(String),
    Error(String),
    /// Windows refuses dictation until "Online speech recognition" is on.
    PrivacyRequired,
}

/// SPERR_SPEECH_PRIVACY_POLICY_NOT_ACCEPTED.
const PRIVACY_NOT_ACCEPTED: u32 = 0x8004_5509;

pub struct Speech {
    commands: Sender<Command>,
    events: Receiver<Event>,
}

impl Speech {
    pub fn spawn(language: String) -> Self {
        let (commands, command_rx) = channel();
        let (event_tx, events) = channel();
        thread::spawn(move || worker(language, command_rx, event_tx));
        Self { commands, events }
    }

    pub fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }

    pub fn try_recv(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }
}

fn worker(language: String, commands: Receiver<Command>, events: Sender<Event>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let finals = Arc::new(Mutex::new(String::new()));
    let session = match setup(&language, finals.clone(), events.clone()) {
        Ok(session) => Some(session),
        Err(err) => {
            let _ = events.send(Event::Error(format!(
                "Reconnaissance vocale Windows indisponible ({err}). Active « Reconnaissance vocale en ligne » dans Paramètres > Confidentialité > Voix, ou tape ta question."
            )));
            None
        }
    };
    let mut listening = false;
    for command in commands {
        let Some(session) = &session else {
            if matches!(command, Command::Stop) {
                let _ = events.send(Event::Final(String::new()));
            }
            continue;
        };
        match command {
            Command::Start if !listening => {
                finals.lock().unwrap().clear();
                match session.StartAsync().and_then(|op| op.join()) {
                    Ok(()) => listening = true,
                    Err(err) if err.code().0 as u32 == PRIVACY_NOT_ACCEPTED => {
                        let _ = events.send(Event::PrivacyRequired);
                    }
                    Err(err) => {
                        let _ = events.send(Event::Error(format!("Impossible d'écouter : {}", err.message())));
                    }
                }
            }
            Command::Stop if listening => {
                listening = false;
                // StopAsync completes after the pending results have been delivered.
                let _ = session.StopAsync().and_then(|op| op.join());
                let text = finals.lock().unwrap().trim().to_string();
                let _ = events.send(Event::Final(text));
            }
            Command::Stop => {
                let _ = events.send(Event::Final(String::new()));
            }
            Command::Start => {}
        }
    }
}

fn setup(
    language: &str,
    finals: Arc<Mutex<String>>,
    events: Sender<Event>,
) -> windows::core::Result<SpeechContinuousRecognitionSession> {
    let recognizer = Language::CreateLanguage(&HSTRING::from(language))
        .and_then(|lang| SpeechRecognizer::Create(&lang))
        .or_else(|_| SpeechRecognizer::new())?;
    let dictation =
        SpeechRecognitionTopicConstraint::Create(SpeechRecognitionScenario::Dictation, &HSTRING::from("dictation"))?;
    recognizer.Constraints()?.Append(&dictation)?;
    let compiled = recognizer.CompileConstraintsAsync()?.join()?;
    if compiled.Status()? != SpeechRecognitionResultStatus::Success {
        return Err(windows::core::Error::new(
            windows::core::HRESULT(0x80004005u32 as i32),
            format!("{:?}", compiled.Status()?),
        ));
    }

    // Live guesses while the user speaks.
    {
        let finals = finals.clone();
        let events = events.clone();
        recognizer.HypothesisGenerated(&TypedEventHandler::new(
            move |_, args: windows::core::Ref<SpeechRecognitionHypothesisGeneratedEventArgs>| {
                if let Some(args) = args.as_ref() {
                    let guess = args.Hypothesis()?.Text()?.to_string_lossy();
                    let done = finals.lock().unwrap().clone();
                    let _ = events.send(Event::Partial(format!("{done} {guess}").trim().to_string()));
                }
                Ok(())
            },
        ))?;
    }

    let session = recognizer.ContinuousRecognitionSession()?;
    // Confirmed phrases.
    {
        let events = events.clone();
        session.ResultGenerated(&TypedEventHandler::new(
            move |_, args: windows::core::Ref<SpeechContinuousRecognitionResultGeneratedEventArgs>| {
                if let Some(args) = args.as_ref() {
                    let phrase = args.Result()?.Text()?.to_string_lossy();
                    let mut all = finals.lock().unwrap();
                    if !phrase.is_empty() {
                        all.push(' ');
                        all.push_str(&phrase);
                    }
                    let _ = events.send(Event::Partial(all.trim().to_string()));
                }
                Ok(())
            },
        ))?;
    }
    // Keep the recognizer alive as long as the session.
    std::mem::forget(recognizer);
    Ok(session)
}

