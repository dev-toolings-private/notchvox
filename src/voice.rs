//! Our own speech-to-text: streams the microphone to the voice server
//! (the `murmure-voice` repository: Parakeet, then an LLM that cleans the text up).
//!
//! A dictation is pasted into the focused app; a question goes to the agent.
//! Each recording runs on its own thread. The UI polls `Event`s.

use std::io::ErrorKind;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context as _, anyhow, bail};
use serde_json::{Value, json};
use tungstenite::{Message, WebSocket};

use crate::audio::{Chunk, Resampler};
use crate::config::Config;
use crate::context::{self, AppContext};
use crate::{config, paste, polish};

/// What the server expects.
const RATE: u32 = 16_000;
/// After the key is released, the voice is still on its way (Bluetooth adds a
/// quarter of a second), and people let go on their last word. The recording
/// goes on for `TAIL_MIN`, then until it is quiet, but never past `TAIL_MAX`.
const TAIL_MIN: Duration = Duration::from_millis(400);
const TAIL_MAX: Duration = Duration::from_millis(1200);
const QUIET: Duration = Duration::from_millis(250);
const CONNECT: Duration = Duration::from_millis(500);
const HANDSHAKE: Duration = Duration::from_secs(3);
/// The cleanup LLM may be slow; past this the server is considered gone.
const ANSWER: Duration = Duration::from_secs(60);
const HEALTH_EVERY: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    /// Cleaned up, then pasted where the user is writing.
    Dictation,
    /// Raw words, for the agent.
    Question,
}

#[derive(Debug, PartialEq)]
pub enum Event {
    /// Text heard so far.
    Partial(String),
    Question(String),
    Pasted,
    /// Nothing to write: silence, or a key brushed by mistake.
    Nothing,
    NoMicrophone,
    Error(String),
}

const OFFLINE: u8 = 0;
const READY: u8 = 1;
/// The server is up but its speech model is not: it would make words up.
const NO_MODEL: u8 = 2;

/// What the user did with the key (or the buttons), seen from the session.
#[derive(Default)]
struct Key {
    released: AtomicBool,
    cancelled: AtomicBool,
}

pub struct Voice {
    config: Arc<Config>,
    dictionary: Arc<Mutex<Vec<polish::Entry>>>,
    state: Arc<AtomicU8>,
    current: Option<(Receiver<Event>, Arc<Key>)>,
}

impl Voice {
    pub fn new(config: Config) -> Self {
        let voice = Self {
            config: Arc::new(config),
            dictionary: Arc::default(),
            state: Arc::new(AtomicU8::new(OFFLINE)),
            current: None,
        };
        let (config, dictionary, state) = (voice.config.clone(), voice.dictionary.clone(), voice.state.clone());
        thread::spawn(move || watch(&config, &dictionary, &state));
        voice
    }

    /// The server answered its last health check, with a working model.
    pub fn ready(&self) -> bool {
        self.state.load(Ordering::Relaxed) == READY
    }

    /// Sends `sound` to the server until it closes, then delivers the text.
    pub fn start(&mut self, mode: Mode, sound: Receiver<Chunk>) {
        self.cancel();
        let (tx, rx) = channel();
        let key = Arc::new(Key::default());
        self.current = Some((rx, key.clone()));
        if self.state.load(Ordering::Relaxed) == NO_MODEL {
            let _ = tx.send(Event::Error("Le serveur vocal tourne, mais Parakeet n'a pas démarré.".into()));
            return;
        }
        let (config, dictionary) = (self.config.clone(), self.dictionary.clone());
        thread::spawn(move || {
            let event = session(mode, &config, &dictionary, sound, &key, &tx)
                .unwrap_or_else(|err| Event::Error(format!("{err:#}")));
            let _ = tx.send(event);
        });
    }

    /// Forgets the current recording: nothing will be pasted or asked.
    pub fn cancel(&mut self) {
        if let Some((_, key)) = self.current.take() {
            key.cancelled.store(true, Ordering::SeqCst);
        }
    }

    /// The user is done speaking: the session ends on the next silence.
    pub fn release(&self) {
        if let Some((_, key)) = &self.current {
            key.released.store(true, Ordering::SeqCst);
        }
    }

    pub fn try_recv(&self) -> Option<Event> {
        self.current.as_ref()?.0.try_recv().ok()
    }
}

fn session(
    mode: Mode,
    config: &Config,
    dictionary: &Mutex<Vec<polish::Entry>>,
    sound: Receiver<Chunk>,
    key: &Key,
    events: &Sender<Event>,
) -> anyhow::Result<Event> {
    let context = (mode == Mode::Dictation).then(|| context::begin(config));
    let mut link = Link::open(&config.server_url, mode)?;
    let mut pcm: Vec<i16> = Vec::new();
    let mut resampler: Option<Resampler> = None;
    let mut broken = false;
    let mut silence = Silence::default();
    let mut released: Option<Instant> = None;
    loop {
        match sound.recv_timeout(Duration::from_millis(30)) {
            Ok(chunk) => {
                let new = resampler.get_or_insert_with(|| Resampler::new(chunk.rate, RATE)).push(&chunk.samples);
                broken = broken || link.send(&new).is_err();
                silence.hear(&new);
                pcm.extend(new);
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if key.cancelled.load(Ordering::SeqCst) {
            return Ok(Event::Nothing);
        }
        if key.released.load(Ordering::SeqCst) {
            let since = released.get_or_insert_with(Instant::now).elapsed();
            if since >= TAIL_MAX || (since >= TAIL_MIN && silence.lasted() >= QUIET) {
                break;
            }
        }
        while !broken {
            match link.poll() {
                Ok(Some(text)) => _ = events.send(Event::Partial(text)),
                Ok(None) => break,
                Err(_) => broken = true,
            }
        }
    }
    // Lets the microphone close now, not after the server's answer.
    drop(sound);
    save_for_debug(&pcm);
    if pcm.is_empty() && released.is_some() {
        bail!("Le micro n'était pas encore prêt. Attends que « Le micro démarre… » disparaisse avant de parler.");
    }
    if pcm.is_empty() {
        return Ok(Event::NoMicrophone);
    }

    let context = context.and_then(context::Pending::finish);
    let heard = if broken { Err(anyhow!("connexion perdue")) } else { link.finish(mode, context.as_ref()) };
    // The connection dropped on the way: the whole recording is still here.
    let heard = heard.or_else(|_| {
        let mut link = Link::open(&config.server_url, mode)?;
        link.send(&pcm)?;
        link.finish(mode, context.as_ref())
    })?;

    if key.cancelled.load(Ordering::SeqCst) || !heard.contains(char::is_alphanumeric) {
        return Ok(Event::Nothing);
    }
    if mode == Mode::Question {
        return Ok(Event::Question(heard));
    }
    let entries = dictionary.lock().unwrap().clone();
    let text = polish::polish(&heard, &config.snippets, &entries);
    paste::paste(&text, config).context("Le texte est dans le presse-papiers, colle-le avec Ctrl+V")?;
    Ok(Event::Pasted)
}

/// Tells how long nobody has been speaking. The noise of the room is learnt
/// from the quietest moment so far.
#[derive(Default)]
struct Silence {
    part: Vec<i16>,
    floor: Option<f32>,
    quiet: u32,
}

impl Silence {
    const PART: usize = RATE as usize / 20; // 50 ms
    /// Someone who speaks from the very start must not pass for the room's noise.
    const LOUDEST_QUIET: f32 = 0.015;

    fn hear(&mut self, samples: &[i16]) {
        self.part.extend(samples);
        while self.part.len() >= Self::PART {
            let sum: f32 = self.part.drain(..Self::PART).map(|s| (f32::from(s) / 32768.0).powi(2)).sum();
            let loud = (sum / Self::PART as f32).sqrt();
            let floor = self.floor.map_or(loud, |f| f.min(loud));
            self.floor = Some(floor);
            self.quiet = if loud < (floor * 3.0 + 0.002).min(Self::LOUDEST_QUIET) { self.quiet + 1 } else { 0 };
        }
    }

    fn lasted(&self) -> Duration {
        Duration::from_millis(50) * self.quiet
    }
}

/// `make debug` keeps the last recording, to find out what the microphone really
/// sends. Off otherwise: nothing said is ever written to disk.
fn save_for_debug(pcm: &[i16]) {
    if std::env::var_os("MURMURE_SAVE_AUDIO").is_none() {
        return;
    }
    let size = (pcm.len() * 2) as u32;
    let mut wav = Vec::with_capacity(44 + size as usize);
    wav.extend(b"RIFF");
    wav.extend((36 + size).to_le_bytes());
    wav.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    wav.extend(RATE.to_le_bytes());
    wav.extend((RATE * 2).to_le_bytes());
    wav.extend(b"\x02\0\x10\0data");
    wav.extend(size.to_le_bytes());
    wav.extend(pcm.iter().flat_map(|s| s.to_le_bytes()));
    let path = std::env::temp_dir().join("murmure-dernier-son.wav");
    match std::fs::write(&path, wav) {
        Ok(()) => eprintln!("murmure: enregistrement gardé dans {}", path.display()),
        Err(err) => eprintln!("murmure: enregistrement non gardé: {err}"),
    }
}

struct Link(WebSocket<TcpStream>);

impl Link {
    fn open(url: &str, mode: Mode) -> anyhow::Result<Self> {
        let host = url
            .trim()
            .strip_prefix("http://")
            .ok_or_else(|| anyhow!("server_url doit commencer par http:// (passe par un tunnel SSH)"))?
            .trim_end_matches('/');
        let connect = || -> anyhow::Result<WebSocket<TcpStream>> {
            let address = host.to_socket_addrs()?.next().context("adresse inconnue")?;
            let stream = TcpStream::connect_timeout(&address, CONNECT)?;
            stream.set_nodelay(true)?;
            stream.set_read_timeout(Some(HANDSHAKE))?;
            let (socket, _) =
                tungstenite::client(format!("ws://{host}/v1/transcribe/ws"), stream).map_err(|err| anyhow!("{err}"))?;
            Ok(socket)
        };
        let socket = connect().map_err(|err| {
            anyhow!("Serveur vocal injoignable sur {host}. Lance le tunnel SSH, puis réessaie. ({err})")
        })?;
        socket.get_ref().set_read_timeout(Some(ANSWER))?;
        let mut link = Self(socket);
        link.say(&json!({ "type": "start", "sample_rate": RATE, "cleanup": mode == Mode::Dictation }))?;
        Ok(link)
    }

    fn say(&mut self, message: &Value) -> anyhow::Result<()> {
        Ok(self.0.send(Message::text(message.to_string()))?)
    }

    fn send(&mut self, samples: &[i16]) -> anyhow::Result<()> {
        // Frames stay well under the server's size limit, even for a full resend.
        for part in samples.chunks(RATE as usize) {
            let bytes: Vec<u8> = part.iter().flat_map(|s| s.to_le_bytes()).collect();
            self.0.send(Message::binary(bytes))?;
        }
        Ok(())
    }

    /// A partial transcript, if one is waiting. Never blocks.
    fn poll(&mut self) -> anyhow::Result<Option<String>> {
        self.0.get_ref().set_nonblocking(true)?;
        let message = self.0.read();
        self.0.get_ref().set_nonblocking(false)?;
        match message {
            Ok(Message::Text(text)) => {
                let value: Value = serde_json::from_str(text.as_str())?;
                Ok(value["text"].as_str().map(String::from))
            }
            Ok(Message::Close(_)) => bail!("connexion fermée"),
            Ok(_) => Ok(None),
            Err(tungstenite::Error::Io(err)) if err.kind() == ErrorKind::WouldBlock => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    /// Ends the recording and waits for the final text.
    fn finish(&mut self, mode: Mode, context: Option<&AppContext>) -> anyhow::Result<String> {
        let mut end = json!({ "type": "end", "cleanup": mode == Mode::Dictation });
        if let Some(context) = context {
            end["context"] = json!(context);
        }
        self.say(&end)?;
        loop {
            match self.0.read().context("Le serveur vocal n'a pas répondu")? {
                Message::Text(text) => {
                    let value: Value = serde_json::from_str(text.as_str())?;
                    if value["type"] == "done" {
                        return Ok(value["text"].as_str().unwrap_or_default().to_string());
                    }
                }
                Message::Close(_) => bail!("Le serveur vocal a coupé la connexion"),
                _ => {}
            }
        }
    }
}

/// Follows the server's health, and sends it the dictionary when it (re)appears
/// or when the file changes.
fn watch(config: &Config, dictionary: &Mutex<Vec<polish::Entry>>, state: &AtomicU8) {
    let agent: ureq::Agent = ureq::Agent::config_builder().timeout_global(Some(HANDSHAKE)).build().into();
    let base = config.server_url.trim().trim_end_matches('/');
    let mut sent = None;
    loop {
        let text = std::fs::read_to_string(config::dir().join("dictionary.txt")).ok();
        let entries = polish::parse_dictionary(text.as_deref().unwrap_or_default());
        dictionary.lock().unwrap().clone_from(&entries);

        let now = health(&agent, base);
        state.store(now, Ordering::Relaxed);
        if now == OFFLINE {
            sent = None;
        } else if text.is_some() && sent.as_ref() != Some(&entries) {
            // Without a file here, the server keeps its own dictionary.
            match agent.put(format!("{base}/v1/dictionary")).send_json(json!({ "entries": entries })) {
                Ok(_) => sent = Some(entries),
                Err(err) => eprintln!("murmure: dictionnaire non envoyé: {err}"),
            }
        }
        thread::sleep(HEALTH_EVERY);
    }
}

fn health(agent: &ureq::Agent, base: &str) -> u8 {
    let Ok(mut response) = agent.get(format!("{base}/health")).call() else {
        return OFFLINE;
    };
    match response.body_mut().read_json::<Value>() {
        Ok(value) if matches!(value["asr"].as_str(), Some("ready" | "mock")) => READY,
        Ok(_) => NO_MODEL,
        Err(_) => OFFLINE,
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;

    /// A server for `connections` recordings. The first one drops after the
    /// first sound when `drop_first`. Returns what each `end` contained.
    fn server(connections: usize, drop_first: bool) -> (String, thread::JoinHandle<Vec<(usize, Value)>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let handle = thread::spawn(move || {
            let mut ends = Vec::new();
            for n in 0..connections {
                let (stream, _) = listener.accept().unwrap();
                let mut socket = tungstenite::accept(stream).unwrap();
                let mut samples = 0;
                while let Ok(message) = socket.read() {
                    match message {
                        Message::Binary(data) => {
                            samples += data.len() / 2;
                            if drop_first && n == 0 {
                                break;
                            }
                            socket.send(Message::text(r#"{"type":"partial","text":"bonjour"}"#)).unwrap();
                        }
                        Message::Text(text) => {
                            let value: Value = serde_json::from_str(text.as_str()).unwrap();
                            if value["type"] == "end" {
                                ends.push((samples, value));
                                socket.send(Message::text(r#"{"type":"raw","text":"brut"}"#)).unwrap();
                                socket.send(Message::text(r#"{"type":"done","text":"Bonjour."}"#)).unwrap();
                                break;
                            }
                        }
                        _ => {}
                    }
                }
            }
            ends
        });
        (url, handle)
    }

    /// Two seconds of sound, less the few milliseconds the resampler still holds.
    const WHOLE: std::ops::RangeInclusive<usize> = 31_900..=32_000;

    /// Plays `chunks` of 100 ms of sound and returns the events.
    fn record(url: &str, chunks: usize) -> Vec<Event> {
        let key = Key::default();
        let config = Config { server_url: url.into(), ..Config::default() };
        let (sound, sound_rx) = channel();
        let (events, events_rx) = channel();
        thread::spawn(move || {
            for _ in 0..chunks {
                sound.send(Chunk { rate: 48_000, samples: vec![0.1; 4_800] }).unwrap();
                thread::sleep(Duration::from_millis(20));
            }
        });
        let last = session(Mode::Question, &config, &Mutex::default(), sound_rx, &key, &events)
            .unwrap_or_else(|err| Event::Error(format!("{err:#}")));
        events_rx.try_iter().chain([last]).collect()
    }

    #[test]
    fn streams_then_returns_the_final_text() {
        let (url, server) = server(1, false);
        let events = record(&url, 20);
        assert_eq!(events.last(), Some(&Event::Question("Bonjour.".into())));
        assert!(events.contains(&Event::Partial("bonjour".into())));
        let ends = server.join().unwrap();
        assert!(WHOLE.contains(&ends[0].0), "{}", ends[0].0);
        // Questions are not cleaned up, and carry no context.
        assert_eq!(ends[0].1["cleanup"], false);
        assert!(ends[0].1.get("context").is_none());
    }

    #[test]
    fn a_dropped_connection_resends_everything() {
        let (url, server) = server(2, true);
        let events = record(&url, 20);
        assert_eq!(events.last(), Some(&Event::Question("Bonjour.".into())));
        let samples = server.join().unwrap()[0].0;
        assert!(WHOLE.contains(&samples), "{samples}");
    }

    #[test]
    fn the_end_waits_for_silence() {
        let voice = |n: usize| (0..n).map(|i| if i % 2 == 0 { 6000 } else { -6000 }).collect::<Vec<i16>>();
        let mut silence = Silence::default();
        silence.hear(&vec![20; 8_000]);
        assert!(silence.lasted() >= QUIET);
        silence.hear(&voice(4_000));
        assert_eq!(silence.lasted(), Duration::ZERO);
        silence.hear(&vec![25; 3_200]);
        assert_eq!(silence.lasted(), Duration::from_millis(200));
    }

    /// Words spoken as the key goes up must reach the server.
    #[test]
    fn what_follows_the_release_is_kept() {
        let (url, server) = server(1, false);
        let config = Config { server_url: url, ..Config::default() };
        let (sound, sound_rx) = channel();
        let key = Arc::new(Key::default());
        let up = key.clone();
        thread::spawn(move || {
            for n in 0..200 {
                if n == 10 {
                    up.released.store(true, Ordering::SeqCst);
                }
                // Loud until 600 ms after the release, then quiet.
                let loud = if n < 40 { 0.3 } else { 0.0 };
                if sound.send(Chunk { rate: 16_000, samples: vec![loud; 320] }).is_err() {
                    return;
                }
                thread::sleep(Duration::from_millis(20));
            }
        });
        session(Mode::Question, &config, &Mutex::default(), sound_rx, &key, &channel().0).unwrap();
        let samples = server.join().unwrap()[0].0;
        assert!((40 * 320..75 * 320).contains(&samples), "{samples}");
    }

    #[test]
    fn problems_are_explained() {
        let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let start = std::time::Instant::now();
        assert!(matches!(&record(&format!("http://{closed}"), 1)[0], Event::Error(e) if e.contains("injoignable")));
        assert!(start.elapsed() < Duration::from_secs(1));
        assert!(matches!(&record("https://example.com", 1)[0], Event::Error(e) if e.contains("http://")));
        let (url, _server) = server(1, false);
        // The sound ends although the key is still down.
        let config = Config { server_url: url, ..Config::default() };
        let silent = channel().1;
        let err = session(Mode::Question, &config, &Mutex::default(), silent, &Key::default(), &channel().0);
        assert_eq!(err.unwrap(), Event::NoMicrophone);
    }
}
