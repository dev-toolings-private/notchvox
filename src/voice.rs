//! Speech-to-text for one recording, by one of two ways:
//! - a cloud provider the user gave a key to (`cloud.rs`), at the end of it;
//! - our own server (a separate program: Parakeet, then Gemma that
//!   cleans the text up), while the user speaks. It also steps in when the
//!   provider fails.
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
use crate::cloud::{self, Cloud};
use crate::config::Config;
use crate::context::{self, AppContext};
use crate::journal::{self, Dictation};
use crate::listener::Listener;
use crate::orca::{self, Agent};
use crate::place::{self, Place};
use crate::t;
use crate::{config, paste, polish};

/// What the server expects.
const RATE: u32 = 16_000;
/// After the key is released, the voice is still on its way (Bluetooth adds a
/// quarter of a second), and people let go on their last word. The recording
/// goes on for `TAIL_MIN`, then until it is quiet, but never past `TAIL_MAX`.
const TAIL_MIN: Duration = Duration::from_millis(400);
const TAIL_MAX: Duration = Duration::from_millis(1200);
const QUIET: Duration = Duration::from_millis(250);
/// Without a key to release: a cough or the click itself is not a sentence yet,
/// and nobody who speaks waits this long.
const SENTENCE: Duration = Duration::from_millis(250);
const NOBODY: Duration = Duration::from_secs(8);
/// An order is short, and nobody thinks in the middle of it.
const ORDER_TAIL: Duration = Duration::from_millis(200);
const ORDER_PAUSE: Duration = Duration::from_millis(600);
/// Times an order may be transcribed ahead of its end: each one is billed.
const AHEAD: usize = 4;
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
    /// Raw words, to carry out: every moment counts.
    Order,
}

#[derive(Debug, PartialEq)]
pub enum Event {
    /// Text heard so far.
    Partial(String),
    /// The user went quiet, and that ended the recording. Another event follows.
    Ended,
    Question(String),
    /// An order was understood, and is on its way: see `Listener`.
    Order,
    /// The text is in place: in that agent of Orca, or in the focused app.
    Written {
        to: Option<Agent>,
        sent: bool,
        /// In a terminal where no agent was seen: Enter may run it.
        shell: bool,
        /// What was written. Empty when « envoie » was said alone.
        text: String,
    },
    /// Nothing to write: silence, or a key brushed by mistake.
    Nothing,
    NoMicrophone,
    /// It worked, but not as chosen. Another event follows.
    Warning(String),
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
    /// No key is held: silence ends the recording.
    hands_free: AtomicBool,
}

pub struct Voice {
    config: Arc<Config>,
    dictionary: Arc<Mutex<Vec<polish::Entry>>>,
    state: Arc<AtomicU8>,
    /// `None`: our server.
    cloud: Option<Cloud>,
    current: Option<(Receiver<Event>, Arc<Key>)>,
}

impl Voice {
    pub fn new(config: Config) -> Self {
        let voice = Self {
            cloud: Cloud::pick(&config.provider),
            config: Arc::new(config),
            dictionary: Arc::default(),
            state: Arc::new(AtomicU8::new(OFFLINE)),
            current: None,
        };
        let (config, dictionary, state) = (voice.config.clone(), voice.dictionary.clone(), voice.state.clone());
        thread::spawn(move || watch(&config, &dictionary, &state));
        voice
    }

    /// Something of the user's choosing can listen: a provider, or our server as of
    /// its last health check.
    pub fn ready(&self) -> bool {
        self.cloud.is_some() || self.server_ready()
    }

    pub fn server_ready(&self) -> bool {
        self.state.load(Ordering::Relaxed) == READY
    }

    /// Changes the settings of the next recordings.
    pub fn edit(&mut self, change: impl FnOnce(&mut Config)) {
        change(Arc::make_mut(&mut self.config));
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    /// See `Config::provider`. Reads the keys again.
    pub fn choose(&mut self, provider: &str) {
        self.cloud = Cloud::pick(provider);
    }

    pub fn cloud(&self) -> Option<&Cloud> {
        self.cloud.as_ref()
    }

    /// Turns `sound` into text, and delivers it: to an agent of Orca, or to the
    /// focused app.
    pub fn start(&mut self, mode: Mode, sound: Receiver<Chunk>, to: Option<Agent>) {
        self.record(mode, sound, to, None);
    }

    /// What is said goes to `listener`, at once.
    pub fn start_order(&mut self, sound: Receiver<Chunk>, listener: Listener) {
        self.record(Mode::Order, sound, None, Some(listener));
    }

    fn record(&mut self, mode: Mode, sound: Receiver<Chunk>, to: Option<Agent>, mut listener: Option<Listener>) {
        self.cancel();
        let (tx, rx) = channel();
        let key = Arc::new(Key::default());
        self.current = Some((rx, key.clone()));
        if self.cloud.is_none() && self.state.load(Ordering::Relaxed) == NO_MODEL {
            let _ = tx.send(Event::Error(t!("server.no_parakeet").into()));
            return;
        }
        let (config, dictionary) = (self.config.clone(), self.dictionary.clone());
        let (cloud, server_ready) = (self.cloud.clone(), self.server_ready());
        thread::spawn(move || {
            let by = By { cloud: cloud.as_ref(), server_ready, to: to.as_ref() };
            let mut log = Dictation {
                at: journal::now(),
                question: mode != Mode::Dictation,
                by: by.cloud.map_or(t!("server.yours"), |cloud| cloud.provider.name).into(),
                ..Dictation::default()
            };
            let result = session(mode, by, &config, &dictionary, sound, &key, &tx, &mut log, listener.as_mut());
            if !key.cancelled.load(Ordering::SeqCst) {
                log.problem = match &result {
                    Err(err) => Some(format!("{err:#}")),
                    Ok(Event::NoMicrophone) => Some(t!("microphone.missing_note").into()),
                    Ok(Event::Nothing) => Some(t!("journal.nothing_heard").into()),
                    Ok(_) => log.problem,
                };
                journal::finished(log);
            }
            let _ = tx.send(result.unwrap_or_else(|err| Event::Error(format!("{err:#}"))));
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

    /// Nothing to release: the recording ends by itself when the user goes quiet.
    pub fn end_on_silence(&self) {
        if let Some((_, key)) = &self.current {
            key.hands_free.store(true, Ordering::SeqCst);
        }
    }

    pub fn try_recv(&self) -> Option<Event> {
        self.current.as_ref()?.0.try_recv().ok()
    }
}

struct By<'a> {
    cloud: Option<&'a Cloud>,
    /// Our server can take over from the provider.
    server_ready: bool,
    /// Who gets the text, when it is not the focused app.
    to: Option<&'a Agent>,
}

#[expect(clippy::too_many_arguments)]
fn session(
    mode: Mode,
    by: By,
    config: &Config,
    dictionary: &Mutex<Vec<polish::Entry>>,
    sound: Receiver<Chunk>,
    key: &Key,
    events: &Sender<Event>,
    log: &mut Dictation,
    mut listener: Option<&mut Listener>,
) -> anyhow::Result<Event> {
    let pressed = Instant::now();
    // The focused app says nothing about a text that goes elsewhere.
    let context = (mode == Mode::Dictation && by.to.is_none()).then(|| context::begin(config));
    if context.is_some() {
        thread::spawn(place::prepare);
    }
    // With our server, say at once that it is away, before the user speaks.
    let mut link = if by.cloud.is_none() { Some(Link::open(&config.server_url, mode, &config.language)?) } else { None };
    let mut pcm: Vec<i16> = Vec::new();
    let mut resampler: Option<Resampler> = None;
    let mut silence = Silence::default();
    let mut released: Option<Instant> = None;
    let mut ahead = Ahead::default();
    if let (Some(listener), Some(cloud)) = (&listener, by.cloud)
        && listener.needs_words()
    {
        cloud.warm();
    }
    let mut understood = false;
    loop {
        let mut last = None;
        match sound.recv_timeout(Duration::from_millis(30)) {
            Ok(chunk) => {
                if pcm.is_empty() {
                    log.opening = pressed.elapsed();
                }
                let new = resampler.get_or_insert_with(|| Resampler::new(chunk.rate, RATE)).push(&chunk.samples);
                if link.as_mut().is_some_and(|link| link.send(&new).is_err()) {
                    link = None;
                }
                silence.hear(&new);
                pcm.extend(new);
                last = Some(chunk);
                if let (Some(listener), Some(cloud)) = (&listener, by.cloud)
                    && listener.needs_words()
                    && silence.spoke()
                    && silence.lasted() >= QUIET
                {
                    ahead.transcribe(silence.loud, cloud, &pcm, config, dictionary);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if key.cancelled.load(Ordering::SeqCst) {
            return Ok(Event::Nothing);
        }
        if let Some(listener) = &mut listener {
            let spoken = Instant::now().checked_sub(silence.lasted()).unwrap_or(pressed);
            if listener.hear(last.as_ref(), &pcm, silence.loud, spoken) {
                understood = true;
                break;
            }
        }
        if key.released.load(Ordering::SeqCst) {
            let since = released.get_or_insert_with(Instant::now).elapsed();
            let tail = if mode == Mode::Order { ORDER_TAIL } else { TAIL_MIN };
            if since >= TAIL_MAX || (since >= tail && silence.lasted() >= QUIET) {
                break;
            }
        }
        if key.hands_free.load(Ordering::SeqCst) && released.is_none() {
            let pause = match mode {
                Mode::Order => ORDER_PAUSE,
                _ => Duration::from_millis(config.end_after_silence_ms).max(QUIET),
            };
            let spoke = silence.spoken() >= SENTENCE;
            if (spoke && silence.lasted() >= pause) || (!spoke && silence.lasted() >= NOBODY) {
                let _ = events.send(Event::Ended);
                break;
            }
        }
        while let Some(open) = &mut link {
            match open.poll() {
                Ok(Some(text)) => _ = events.send(Event::Partial(text)),
                Ok(None) => break,
                Err(_) => link = None,
            }
        }
    }
    let spoken = Instant::now().checked_sub(silence.lasted()).unwrap_or(pressed);
    // Lets the microphone close now, not after the server's answer.
    drop(sound);
    log.sound = Duration::from_secs_f64(pcm.len() as f64 / f64::from(RATE));
    log.microphone = journal::microphone().map_or(String::new(), |(name, _)| name);
    save_for_debug(&pcm);
    if understood {
        return Ok(Event::Order);
    }
    if pcm.is_empty() && released.is_some() {
        bail!(t!("microphone.not_ready"));
    }
    if pcm.is_empty() {
        return Ok(Event::NoMicrophone);
    }

    // Given noise alone, speech models make words up.
    if !silence.spoke() {
        return Ok(Event::Nothing);
    }

    if let Some(listener) = &mut listener
        && listener.finish(&pcm, silence.loud, spoken, || key.cancelled.load(Ordering::SeqCst))
    {
        return Ok(Event::Order);
    }
    if key.cancelled.load(Ordering::SeqCst) {
        return Ok(Event::Nothing);
    }

    let context = context.and_then(context::Pending::finish);
    log.app = context.as_ref().map_or(String::new(), |c| c.app.clone());
    let sent = Instant::now();
    let entries = dictionary.lock().unwrap().clone();
    // The whole recording again: the connection dropped on the way, or never was.
    let whole = || {
        let mut link = Link::open(&config.server_url, mode, &config.language)?;
        link.send(&pcm)?;
        link.finish(mode, context.as_ref())
    };
    let heard = match (by.cloud, link) {
        (Some(_), _) if let Some(raw) = ahead.take(silence.loud) => {
            Heard { text: raw.clone(), raw, cleanup: Duration::ZERO, send: false }
        }
        (Some(cloud), _) => by_cloud(cloud, mode, &pcm, config, &log.app, &entries).or_else(|err| {
            if !by.server_ready {
                return Err(err);
            }
            let heard = whole().map_err(|_| anyhow!("{err:#}"))?;
            log.by = t!("server.yours").into();
            log.problem = Some(format!("{err:#}"));
            let _ = events.send(Event::Warning(t!("server.took_over", error = format_args!("{err:#}"))));
            Ok(heard)
        })?,
        (None, Some(mut link)) => link.finish(mode, context.as_ref()).or_else(|_| whole())?,
        (None, None) => whole()?,
    };
    log.cleanup = heard.cleanup;
    log.transcription = sent.elapsed().saturating_sub(heard.cleanup);
    log.heard = heard.raw;
    let mut asked = heard.send;
    let mut heard = heard.text;
    if mode == Mode::Dictation && config.send == "voice" {
        let (text, order) = polish::take_send(&heard);
        (heard, asked) = (text, asked || order);
    }

    if key.cancelled.load(Ordering::SeqCst) || (!asked && !heard.contains(char::is_alphanumeric)) {
        return Ok(Event::Nothing);
    }
    match mode {
        Mode::Question => return Ok(Event::Question(heard)),
        Mode::Order => {
            if let Some(listener) = listener {
                listener.words(heard, spoken);
            }
            return Ok(Event::Order);
        }
        Mode::Dictation => {}
    }
    let text = polish::polish(&heard, &config.snippets, &entries);
    log.written.clone_from(&text);
    let start = Instant::now();
    let mut sent = asked || config.send == "direct";
    let mut shell = false;
    match by.to {
        Some(agent) => {
            log.app = agent.label();
            write(agent, &text, sent)?;
            log.paste = start.elapsed();
        }
        None => {
            shell = type_in(&text, config)?;
            // What was dictated must not become a command by itself.
            sent &= asked || !shell;
            if !text.is_empty() {
                // Giving the clipboard back comes after: the text is already there.
                log.paste = start.elapsed().saturating_sub(Duration::from_millis(config.clipboard_restore_ms));
            }
            if sent {
                paste::enter()?;
            }
        }
    }
    Ok(Event::Written { to: by.to.cloned(), sent, shell, text })
}

/// Writes where the user is writing. `true` when that is a bare terminal: there the
/// text stays on one line, or it would run by halves.
pub fn type_in(text: &str, config: &Config) -> anyhow::Result<bool> {
    let shell = place::in_front(config.send == "direct") == Place::Shell;
    let text = if shell { text.split_whitespace().collect::<Vec<_>>().join(" ") } else { text.to_string() };
    if !text.is_empty() {
        paste::paste(&text, config).context(t!("paste.in_clipboard"))?;
    }
    Ok(shell)
}

/// An empty text is « envoie » said alone: what is already there leaves.
pub fn write(agent: &Agent, text: &str, send: bool) -> anyhow::Result<()> {
    if text.is_empty() {
        return orca::send(agent);
    }
    orca::write(agent, text, send).map_err(|err| match paste::copy(text) {
        Ok(()) => err.context(t!("orca.in_clipboard")),
        Err(_) => err,
    })
}

/// Words, as heard and once tidied up.
struct Heard {
    raw: String,
    text: String,
    cleanup: Duration,
    /// « Envoie » was said at the end, and taken out before the cleanup.
    send: bool,
}

fn by_cloud(
    cloud: &Cloud,
    mode: Mode,
    pcm: &[i16],
    config: &Config,
    app: &str,
    dictionary: &[polish::Entry],
) -> anyhow::Result<Heard> {
    let raw = cloud.transcribe(pcm, RATE, &config.language, dictionary)?;
    let (words, send) = match mode {
        Mode::Dictation if config.send == "voice" => polish::take_send(&raw),
        _ => (raw.clone(), false),
    };
    if mode != Mode::Dictation || !cloud::needs_cleanup(&words) {
        return Ok(Heard { text: words, raw, cleanup: Duration::ZERO, send });
    }
    let start = Instant::now();
    // Untidy words are better than none.
    let text = cloud.clean(&words, app, &config.language, dictionary).unwrap_or_else(|err| {
        journal::note(t!("journal.not_cleaned", error = format_args!("{err:#}")));
        words.clone()
    });
    Ok(Heard { raw, text, cleanup: start.elapsed(), send })
}

/// An order transcribed during the silence that may end it: when it does, the words are
/// there, or almost.
#[derive(Default)]
struct Ahead {
    /// How much had been said by then, as `Silence::loud`.
    said: u32,
    times: usize,
    words: Option<Receiver<anyhow::Result<String>>>,
}

impl Ahead {
    fn transcribe(
        &mut self,
        said: u32,
        cloud: &Cloud,
        pcm: &[i16],
        config: &Config,
        dictionary: &Mutex<Vec<polish::Entry>>,
    ) {
        if self.said == said || self.times == AHEAD {
            return;
        }
        (self.said, self.times) = (said, self.times + 1);
        let (tx, rx) = channel();
        self.words = Some(rx);
        let (cloud, pcm, language) = (cloud.clone(), pcm.to_vec(), config.language.clone());
        let dictionary = dictionary.lock().unwrap().clone();
        thread::spawn(move || tx.send(cloud.transcribe(&pcm, RATE, &language, &dictionary)));
    }

    /// The words, if nothing was said since. A failure is left to the usual way.
    fn take(self, said: u32) -> Option<String> {
        self.words.filter(|_| self.said == said)?.recv().ok()?.ok()
    }
}

/// Tells how long nobody has been speaking. The noise of the room is learnt
/// from the quietest moment so far.
#[derive(Default)]
struct Silence {
    part: Vec<i16>,
    floor: Option<f32>,
    quiet: u32,
    loud: u32,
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
            if loud < (floor * 3.0 + 0.002).min(Self::LOUDEST_QUIET) {
                self.quiet += 1;
            } else {
                self.quiet = 0;
                self.loud += 1;
            }
        }
    }

    fn lasted(&self) -> Duration {
        Duration::from_millis(50) * self.quiet
    }

    /// Time that was not silent, pauses left out.
    fn spoken(&self) -> Duration {
        Duration::from_millis(50) * self.loud
    }

    /// Enough sound for one short word.
    fn spoke(&self) -> bool {
        self.loud >= 3
    }
}

/// Keeps the last recording, to find out what the microphone really sends.
fn save_for_debug(pcm: &[i16]) {
    if journal::keeps_sound()
        && let Err(err) = std::fs::write(journal::sound_file(), cloud::wav(pcm, RATE))
    {
        journal::note(t!("journal.not_kept", error = err));
    }
}

struct Link(WebSocket<TcpStream>);

impl Link {
    /// `language` is the one spoken, as in the settings: the server picks its cleanup
    /// prompt by it. Empty, the server decides.
    fn open(url: &str, mode: Mode, language: &str) -> anyhow::Result<Self> {
        let host =
            url.trim().strip_prefix("http://").ok_or_else(|| anyhow!(t!("server.needs_http")))?.trim_end_matches('/');
        let connect = || -> anyhow::Result<WebSocket<TcpStream>> {
            let address = host.to_socket_addrs()?.next().context(t!("server.address"))?;
            let stream = TcpStream::connect_timeout(&address, CONNECT)?;
            stream.set_nodelay(true)?;
            stream.set_read_timeout(Some(HANDSHAKE))?;
            let (socket, _) =
                tungstenite::client(format!("ws://{host}/v1/transcribe/ws"), stream).map_err(|err| anyhow!("{err}"))?;
            Ok(socket)
        };
        let socket = connect().map_err(|err| anyhow!(t!("server.unreachable", host = host, error = err)))?;
        socket.get_ref().set_read_timeout(Some(ANSWER))?;
        let mut link = Self(socket);
        let mut start = json!({ "type": "start", "sample_rate": RATE, "cleanup": mode == Mode::Dictation });
        if !language.trim().is_empty() {
            start["language"] = json!(language.trim());
        }
        link.say(&start)?;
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
            Ok(Message::Close(_)) => bail!(t!("server.closed")),
            Ok(_) => Ok(None),
            Err(tungstenite::Error::Io(err)) if err.kind() == ErrorKind::WouldBlock => Ok(None),
            Err(err) => Err(err.into()),
        }
    }

    /// Ends the recording and waits for the final text.
    fn finish(&mut self, mode: Mode, context: Option<&AppContext>) -> anyhow::Result<Heard> {
        let mut end = json!({ "type": "end", "cleanup": mode == Mode::Dictation });
        if let Some(context) = context {
            end["context"] = json!(context);
        }
        self.say(&end)?;
        loop {
            match self.0.read().context(t!("server.silent"))? {
                Message::Text(text) => {
                    let value: Value = serde_json::from_str(text.as_str())?;
                    if value["type"] == "done" {
                        let text = |field: &str| value[field].as_str().unwrap_or_default().to_string();
                        let cleanup = value["timings"]["llm_ms"].as_f64().unwrap_or(0.0).max(0.0) / 1000.0;
                        return Ok(Heard {
                            raw: text("raw_text"),
                            text: text("text"),
                            cleanup: Duration::from_secs_f64(cleanup),
                            send: false,
                        });
                    }
                }
                Message::Close(_) => bail!(t!("server.hung_up")),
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
        } else if text.is_some() && sent.as_ref() != Some(&entries) && (sent.is_some() || !entries.is_empty()) {
            // Without a file here, the server keeps its own dictionary.
            match agent.put(format!("{base}/v1/dictionary")).send_json(json!({ "entries": entries })) {
                Ok(_) => sent = Some(entries),
                Err(err) => journal::note(t!("journal.dictionary", error = err)),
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

/// Says that recording to `listener`, as a microphone would, and tells when its last word
/// was really said. Without a provider, whatever is sent goes to a server of ours, that
/// understands nothing.
#[cfg(test)]
pub fn say(sound: Vec<i16>, listener: &mut Listener, cloud: Option<&Cloud>) -> Instant {
    let last = sound.iter().rposition(|sample| sample.unsigned_abs() > 500).unwrap_or(0);
    let (key, (to, from)) = (Key { hands_free: AtomicBool::new(true), ..Key::default() }, channel());
    let start = Instant::now();
    thread::spawn(move || {
        for at in 0u32.. {
            let from = at as usize * RATE as usize / 100;
            let sample = |n| if n <= last { f32::from(sound[n]) / 32768.0 } else { 0.0 };
            let samples = (from..from + RATE as usize / 100).map(sample).collect();
            thread::sleep((start + Duration::from_millis(10) * (at + 1)).duration_since(Instant::now()));
            if to.send(Chunk { rate: RATE, samples }).is_err() {
                return;
            }
        }
    });
    let by = By { cloud, server_ready: false, to: None };
    let (events, mut log) = (channel().0, Dictation::default());
    let mut config = Config::default();
    if cloud.is_none() {
        config.server_url = tests::server(1, false).0;
    }
    session(Mode::Order, by, &config, &Mutex::default(), from, &key, &events, &mut log, Some(listener))
        .unwrap();
    start + Duration::from_secs_f64(last as f64 / f64::from(RATE))
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;
    use crate::ear::{Ear, Sentences};
    use crate::listener::{Heard, Known};
    use crate::live::{self, Line, Live};

    /// A server for `connections` recordings. The first one drops after the
    /// first sound when `drop_first`. Returns what each `end` contained, with the
    /// `start` of its recording beside it.
    pub fn server(connections: usize, drop_first: bool) -> (String, thread::JoinHandle<Vec<(usize, Value)>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let handle = thread::spawn(move || {
            let mut ends = Vec::new();
            for n in 0..connections {
                let (stream, _) = listener.accept().unwrap();
                let mut socket = tungstenite::accept(stream).unwrap();
                let mut samples = 0;
                let mut started = Value::Null;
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
                            let mut value: Value = serde_json::from_str(text.as_str()).unwrap();
                            if value["type"] == "start" {
                                started = value;
                            } else if value["type"] == "end" {
                                value["start"] = started.clone();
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

    const SERVER: By = By { cloud: None, server_ready: true, to: None };

    /// Plays `chunks` of 100 ms of sound and returns the events.
    fn record(url: &str, chunks: usize) -> Vec<Event> {
        record_by(SERVER, url, chunks, 0.1)
    }

    fn record_by(by: By, url: &str, chunks: usize, loud: f32) -> Vec<Event> {
        let key = Key::default();
        let config = Config { server_url: url.into(), ..Config::default() };
        let (sound, sound_rx) = channel();
        let (events, events_rx) = channel();
        thread::spawn(move || {
            for _ in 0..chunks {
                sound.send(Chunk { rate: 48_000, samples: vec![loud; 4_800] }).unwrap();
                thread::sleep(Duration::from_millis(20));
            }
        });
        let last =
            session(Mode::Question, by, &config, &Mutex::default(), sound_rx, &key, &events, &mut Dictation::default(), None)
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
        // The server is told the language spoken, to pick its cleanup prompt.
        assert_eq!(ends[0].1["start"]["language"], "fr");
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
    fn a_provider_listens_instead_of_the_server() {
        let (cloud, seen) = cloud::tests::provider(vec![(200, r#"{"text":"Par la clé."}"#)]);
        // No server behind this address: it must not even be tried.
        let events =
            record_by(By { cloud: Some(&cloud), server_ready: false, to: None }, "http://127.0.0.1:1", 10, 0.1);
        assert_eq!(events, [Event::Question("Par la clé.".into())]);
        assert_eq!(seen.join().unwrap().len(), 1);
    }

    #[test]
    fn the_server_takes_over_from_a_provider_that_fails() {
        let (url, server) = server(1, false);
        let (cloud, _seen) = cloud::tests::provider(vec![(401, "{}"), (401, "{}")]);
        let events = record_by(By { cloud: Some(&cloud), server_ready: true, to: None }, &url, 20, 0.1);
        assert!(matches!(&events[0], Event::Warning(w) if w.contains("refuse ta clé") && w.contains("relais")));
        assert_eq!(events[1], Event::Question("Bonjour.".into()));
        assert!(WHOLE.contains(&server.join().unwrap()[0].0));
        // Without a server, the refusal itself is the answer.
        let events = record_by(By { cloud: Some(&cloud), server_ready: false, to: None }, &url, 10, 0.1);
        assert!(matches!(&events[..], [Event::Error(e)] if e.contains("refuse ta clé")));
    }

    #[test]
    fn silence_is_never_sent_to_a_provider() {
        let (cloud, _seen) = cloud::tests::provider(vec![(200, r#"{"text":"Sous-titres"}"#)]);
        let events =
            record_by(By { cloud: Some(&cloud), server_ready: false, to: None }, "http://127.0.0.1:1", 10, 0.0005);
        assert_eq!(events, [Event::Nothing]);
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

    /// Plays sounds of 100 ms, loud or not, to a session nobody has to stop.
    fn hands_free(url: &str, sounds: &[bool], pause: u64) -> (Vec<Event>, Duration) {
        let key = Key::default();
        key.hands_free.store(true, Ordering::SeqCst);
        let config = Config { server_url: url.into(), end_after_silence_ms: pause, ..Config::default() };
        let (sound, sound_rx) = channel();
        for loud in sounds {
            let samples = if *loud { vec![0.3; 1_600] } else { vec![0.0; 1_600] };
            sound.send(Chunk { rate: 16_000, samples }).unwrap();
        }
        let (events, events_rx) = channel();
        let mut log = Dictation::default();
        let last = session(Mode::Question, SERVER, &config, &Mutex::default(), sound_rx, &key, &events, &mut log, None);
        (events_rx.try_iter().chain([last.unwrap()]).filter(|e| !matches!(e, Event::Partial(_))).collect(), log.sound)
    }

    #[test]
    fn silence_ends_what_a_click_started() {
        let (url, _server) = server(1, false);
        // Quiet, a click, two words with a pause to think, then silence.
        let sounds: Vec<bool> = [(5, false), (1, true), (9, false), (4, true), (8, false), (4, true), (40, false)]
            .iter()
            .flat_map(|(count, loud)| vec![*loud; *count])
            .collect();
        let (events, sound) = hands_free(&url, &sounds, 1_000);
        assert_eq!(events, [Event::Ended, Event::Question("Bonjour.".into())]);
        // Neither the click nor the pause ended it: 3.1 s, and the second of silence.
        assert!((4_000..4_250).contains(&sound.as_millis()), "{sound:?}");
    }

    #[test]
    fn nobody_speaking_ends_it_too() {
        let (url, _server) = server(1, false);
        let (events, sound) = hands_free(&url, &[false; 120], 1_000);
        assert_eq!(events, [Event::Ended, Event::Nothing]);
        assert!((7_900..8_300).contains(&sound.as_millis()), "{sound:?}");
    }

    /// Says an order, 100 ms of it every 20 ms, to a provider that gives these answers.
    /// Nothing on this PC understands it, and `live` may.
    fn order(sounds: &[(usize, bool)], answers: Vec<(u16, &'static str)>, live: Option<Live>) -> (Heard, usize) {
        let (cloud, seen) = cloud::tests::provider(answers);
        let key = Key::default();
        key.hands_free.store(true, Ordering::SeqCst);
        let (sound, sound_rx) = channel();
        let sounds: Vec<bool> = sounds.iter().flat_map(|(count, loud)| vec![*loud; *count]).collect();
        thread::spawn(move || {
            for loud in sounds {
                let samples = vec![if loud { 0.3 } else { 0.0 }; 1_600];
                if sound.send(Chunk { rate: 16_000, samples }).is_err() {
                    return;
                }
                thread::sleep(Duration::from_millis(20));
            }
        });
        let by = By { cloud: Some(&cloud), server_ready: false, to: None };
        let (config, mut log) = (Config::default(), Dictation::default());
        let ((known, known_rx), (to, heard)) = (channel(), channel());
        known.send(Known { sentences: Sentences::default(), screen: Some("0 button Envoyer".into()) }).unwrap();
        let mut listener = Listener::new(known_rx, Ear::open("none"), live, to);
        let (key, events) = (&key, channel().0);
        let event =
            session(Mode::Order, by, &config, &Mutex::default(), sound_rx, key, &events, &mut log, Some(&mut listener));
        assert_eq!(event.unwrap(), Event::Order);
        (heard.recv().unwrap(), seen.join().unwrap().len())
    }

    /// The first answer is for the connection opened in advance.
    #[test]
    fn an_order_is_transcribed_during_the_silence_that_ends_it() {
        let answers = vec![(200, "{}"), (200, r#"{"text":"Descends."}"#)];
        let (heard, requests) = order(&[(5, true), (12, false)], answers, None);
        assert_eq!((heard.words.as_deref(), requests), (Some("Descends."), 2));
        // The silence was part of the wait, and counts as such.
        assert!(heard.spoken.elapsed() >= ORDER_PAUSE);
    }

    #[test]
    fn an_order_that_goes_on_after_a_pause_is_heard_whole() {
        let answers = vec![(200, "{}"), (200, r#"{"text":"Ouvre"}"#), (200, r#"{"text":"Ouvre Slack."}"#)];
        let (heard, requests) = order(&[(4, true), (4, false), (4, true), (12, false)], answers, None);
        assert_eq!((heard.words.as_deref(), requests), (Some("Ouvre Slack."), 3));
    }

    #[test]
    fn a_model_that_listens_needs_no_words() {
        let (line, _seen) = live::tests::provider(vec![r#"{"acts":[],"done":true}"#]);
        let live = Live::open(line, String::new(), false);
        let (heard, requests) = order(&[(5, true), (30, false)], vec![], Some(live));
        assert_eq!((heard.words, requests), (None, 0));
        assert_eq!(heard.plan.as_deref(), Some(r#"{"acts":[],"done":true}"#));
        assert!(heard.live.is_some());
    }

    #[test]
    fn a_model_that_fails_leaves_it_to_the_words() {
        let line = Line { url: "ws://127.0.0.1:9/".into(), key: "key".into(), model: "model", name: "Test" };
        let live = Live::open(line, String::new(), false);
        let (heard, _) = order(&[(5, true), (30, false)], vec![(200, r#"{"text":"Descends."}"#)], Some(live));
        assert_eq!((heard.words.as_deref(), heard.plan), (Some("Descends."), None));
    }

    /// Words spoken as the key goes up must reach the server.
    #[test]
    fn what_follows_the_release_is_kept() {
        let (url, server) = server(1, false);
        let config = Config { server_url: url, ..Config::default() };
        let (sound, sound_rx) = channel();
        let key = Arc::new(Key::default());
        let mut log = Dictation::default();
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
        session(Mode::Question, SERVER, &config, &Mutex::default(), sound_rx, &key, &channel().0, &mut log, None).unwrap();
        assert!(log.sound > Duration::from_millis(800) && log.opening < Duration::from_millis(200));
        assert!(!log.transcription.is_zero() && log.cleanup.is_zero());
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
        let err = session(
            Mode::Question,
            SERVER,
            &config,
            &Mutex::default(),
            silent,
            &Key::default(),
            &channel().0,
            &mut Dictation::default(),
            None,
        );
        assert_eq!(err.unwrap(), Event::NoMicrophone);
    }
}
