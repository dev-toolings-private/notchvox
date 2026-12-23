//! Prototype. Listens to an order while it is said, with two ears at once: the one of this
//! PC (`ear.rs`) for the simple ones, and a model of the user's provider (`live.rs`) for
//! all the others. The first short pause is enough for both. When neither can answer, the
//! recording is transcribed as a dictation is.

use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use crate::audio::{Chunk, Resampler};
use crate::ear::{Ear, Guess, Sentences};
use crate::live::{self, Live, Shown};
use crate::{journal, t};

/// Words said without a break still have holes: under this, nothing is over.
const PAUSE: Duration = Duration::from_millis(100);
/// Before an act that a longer order could have meant otherwise.
const SETTLED: Duration = Duration::from_millis(150);
/// Below, the ear is guessing: see `Guess::sure`.
const SURE: f32 = 0.8;
/// The sound of one short word, in parts of `PART`.
const WORD: u32 = 3;
/// What `said` counts.
const PART: Duration = Duration::from_millis(50);
/// A provider this slow will not answer.
const LONGEST: Duration = Duration::from_secs(6);

/// What the window in front gives to say.
pub struct Known {
    pub sentences: Sentences,
    /// For the model. `None`: this must not leave the PC.
    pub screen: Option<Shown>,
}

/// An order, as far as it was understood.
pub struct Heard {
    /// When its last word was said.
    pub spoken: Instant,
    pub words: Option<String>,
    /// What the model wants to do, as JSON.
    pub plan: Option<String>,
    /// The model that heard it, to go on with.
    pub live: Option<Live>,
}

pub struct Listener {
    known: Receiver<Known>,
    screen: Option<Shown>,
    ready: bool,
    ear: Option<Ear>,
    live: Option<Live>,
    finer: Option<Resampler>,
    /// How much had been said at the last pause.
    tried: u32,
    /// The ear answered about that pause.
    answered: bool,
    guess: Option<Guess>,
    asked: bool,
    to: Sender<Heard>,
}

impl Listener {
    pub fn new(known: Receiver<Known>, ear: Ear, live: Option<Live>, to: Sender<Heard>) -> Self {
        Self {
            known,
            screen: None,
            ready: false,
            ear: Some(ear),
            live,
            finer: None,
            tried: 0,
            answered: false,
            guess: None,
            asked: false,
            to,
        }
    }

    /// Will the recording have to be transcribed, if the ear does not understand?
    pub fn needs_words(&self) -> bool {
        self.live.is_none()
    }

    /// The order so far: `whole` at `ear::RATE`, and the last piece as the microphone gave
    /// it. `said` is how much of it is not silence, and `spoken` the last time it was not.
    /// `true` once the order is understood, and on its way: nothing is left to record.
    pub fn hear(&mut self, last: Option<&Chunk>, whole: &[i16], said: u32, spoken: Instant) -> bool {
        if let (Some(chunk), Some(live)) = (last, &self.live) {
            let finer = self.finer.get_or_insert_with(|| Resampler::new(chunk.rate, live::RATE));
            live.hear(finer.push(&chunk.samples));
        }
        match self.known.try_recv() {
            // Twice at most: the names, then with the texts in sight.
            Ok(known) => {
                if let Some(ear) = &self.ear {
                    ear.expect(known.sentences);
                }
                self.screen = known.screen;
                self.ready = true;
                if self.screen.is_none() {
                    self.live = None;
                }
            }
            // The window could not be read, and that was told.
            Err(TryRecvError::Disconnected) if !self.ready => {
                (self.ready, self.ear, self.live) = (true, None, None);
            }
            Err(_) => {}
        }
        if !self.ready || said < WORD {
            return false;
        }
        let quiet = spoken.elapsed();
        if said != self.tried {
            self.guess = None;
            if std::mem::take(&mut self.asked)
                && let Some(live) = &mut self.live
            {
                live.never_mind();
            }
            if quiet < PAUSE {
                return false;
            }
            (self.tried, self.answered) = (said, false);
            if self.ear.as_ref().is_none_or(|ear| !ear.hear(said, whole)) {
                self.ear = None;
                self.ask();
            }
        }
        match self.ear.as_ref().map(Ear::try_recv) {
            Some(Ok((number, guess))) if number == said => {
                self.answered = true;
                self.guess = guess.filter(|guess| guess.sure >= SURE && guess.lasted >= PART * said * 7 / 10);
                if self.guess.is_none() {
                    self.ask();
                }
            }
            // Windows does not hear that language.
            Some(Err(TryRecvError::Disconnected)) => {
                self.ear = None;
                self.ask();
            }
            _ => {}
        }
        if quiet >= SETTLED
            && let Some(guess) = self.guess.take()
        {
            return self.send(spoken, Some(guess.words), None);
        }
        if self.asked {
            match self.live.as_ref().and_then(Live::try_recv) {
                Some(Ok(plan)) => return self.send(spoken, None, Some(plan)),
                Some(Err(err)) => {
                    journal::note(t!("order.live_failed", error = format_args!("{err:#}")));
                    (self.live, self.asked) = (None, false);
                }
                None => {}
            }
        }
        false
    }

    /// The recording is over: waits for what may still come. `false`: it is to be
    /// transcribed, then see `words`.
    pub fn finish(&mut self, whole: &[i16], said: u32, spoken: Instant, given_up: impl Fn() -> bool) -> bool {
        let start = Instant::now();
        // The user let the key go, perhaps on the last word.
        let spoken = spoken.min(start.checked_sub(SETTLED).unwrap_or(spoken));
        while start.elapsed() < LONGEST && !given_up() {
            if self.hear(None, whole, said, spoken) {
                return true;
            }
            let ear_is_done = self.ear.is_none() || (self.answered && self.guess.is_none());
            if self.ready && ear_is_done && !self.asked {
                return false;
            }
            thread::sleep(Duration::from_millis(5));
        }
        false
    }

    /// What the recording said, transcribed.
    pub fn words(&mut self, words: String, spoken: Instant) {
        self.live = None;
        self.send(spoken, Some(words), None);
    }

    fn ask(&mut self) {
        if let (Some(live), Some(screen)) = (&mut self.live, &self.screen) {
            live.ask(screen.clone());
            self.asked = true;
        }
    }

    fn send(&mut self, spoken: Instant, words: Option<String>, plan: Option<String>) -> bool {
        self.to.send(Heard { spoken, words, plan, live: self.live.take() }).is_ok()
    }
}
