//! Prototype. A model of the user's provider that listens while they speak, and answers
//! with acts instead of words: no transcription in between. For the orders `ear.rs` does
//! not know.
//!
//! The voice goes as it is said. What is on the screen only goes once asked for.

use std::collections::VecDeque;
use std::io::ErrorKind;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::thread;
use std::time::Duration;

use anyhow::{Context as _, anyhow, bail};
use data_encoding::BASE64;
use serde_json::{Value, json};
use tungstenite::client::IntoClientRequest;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};

use crate::hands::KEYS;
use crate::t;

/// What these models take.
pub const RATE: u32 = 24_000;
const CONNECT: Duration = Duration::from_secs(3);
/// Between two looks at what the provider said.
const TICK: Duration = Duration::from_millis(5);

/// Where such a model is, for `Live::open`. No `Debug`: it holds the key.
pub struct Line {
    pub url: String,
    pub key: String,
    pub model: &'static str,
    pub name: &'static str,
}

enum Say {
    Sound(Vec<i16>),
    Ask { number: u32, known: String, goes_on: bool },
    NeverMind,
}

pub struct Live {
    say: Sender<Say>,
    answers: Receiver<Answer>,
    /// The last question. An answer to another one comes too late.
    asked: u32,
}

/// With the number of its question. A failure is about them all.
type Answer = anyhow::Result<(u32, String)>;

impl Live {
    /// Connects on its own thread: the user is already speaking.
    pub fn open(line: Line, instructions: String) -> Self {
        let (say, said) = channel();
        let (tell, answers) = channel();
        thread::spawn(move || {
            if let Err(err) = follow(&line, &instructions, &said, &tell) {
                let _ = tell.send(Err(err.context(t!("cloud.unreachable", name = line.name))));
            }
        });
        Self { say, answers, asked: 0 }
    }

    /// At `RATE`.
    pub fn hear(&self, sound: Vec<i16>) {
        let _ = self.say.send(Say::Sound(sound));
    }

    /// After the last sound of an order: what to do? `known` is what is on the screen.
    pub fn ask(&mut self, known: String) {
        self.question(known, false);
    }

    /// Its acts are done, and it wanted to see what they changed.
    pub fn go_on(&mut self, known: String) {
        self.question(known, true);
    }

    fn question(&mut self, known: String, goes_on: bool) {
        self.asked += 1;
        let _ = self.say.send(Say::Ask { number: self.asked, known, goes_on });
    }

    /// The user had not finished.
    pub fn never_mind(&mut self) {
        self.asked += 1;
        let _ = self.say.send(Say::NeverMind);
    }

    /// The acts, as JSON: see `order_prompt.txt`.
    pub fn try_recv(&self) -> Option<anyhow::Result<String>> {
        loop {
            match self.answers.try_recv() {
                Ok(Ok((number, _))) if number != self.asked => {}
                Ok(answer) => return Some(answer.map(|(_, acts)| acts)),
                Err(TryRecvError::Empty) => return None,
                Err(TryRecvError::Disconnected) => return Some(Err(anyhow!(t!("order.bad_answer")))),
            }
        }
    }
}

type Socket = WebSocket<MaybeTlsStream<TcpStream>>;

fn follow(
    line: &Line,
    instructions: &str,
    said: &Receiver<Say>,
    tell: &Sender<Answer>,
) -> anyhow::Result<()> {
    let mut socket = connect(line)?;
    send(&mut socket, &session(line.model, instructions))?;
    // Questions not answered yet: answers come in that order, cancelled or not.
    let mut asked = VecDeque::new();
    let mut call: Option<String> = None;
    let mut answered = false;
    let mut waiting = VecDeque::new();
    loop {
        match said.recv_timeout(TICK) {
            Ok(say) => waiting.push_back(say),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(()),
        }
        waiting.extend(said.try_iter());
        while let Some(say) = waiting.pop_front() {
            match say {
                Say::Sound(sound) => {
                    let bytes: Vec<u8> = sound.iter().flat_map(|sample| sample.to_le_bytes()).collect();
                    send(&mut socket, &json!({ "type": "input_audio_buffer.append", "audio": BASE64.encode(&bytes) }))?;
                }
                Say::Ask { number, known, goes_on } => {
                    if let Some(id) = call.take().filter(|_| goes_on) {
                        let item = json!({ "type": "function_call_output", "call_id": id, "output": "done" });
                        send(&mut socket, &json!({ "type": "conversation.item.create", "item": item }))?;
                    }
                    if !goes_on {
                        send(&mut socket, &json!({ "type": "input_audio_buffer.commit" }))?;
                    }
                    let content = json!([{ "type": "input_text", "text": known }]);
                    let item = json!({ "type": "message", "role": "user", "content": content });
                    send(&mut socket, &json!({ "type": "conversation.item.create", "item": item }))?;
                    send(&mut socket, &json!({ "type": "response.create" }))?;
                    asked.push_back(number);
                }
                Say::NeverMind if !asked.is_empty() => send(&mut socket, &json!({ "type": "response.cancel" }))?,
                Say::NeverMind => {}
            }
        }
        while let Some(event) = poll(&mut socket)? {
            match event["type"].as_str().unwrap_or_default() {
                // The acts are whole: no need to wait for the end of the answer.
                "response.function_call_arguments.done" if !answered => {
                    let Some(number) = asked.front() else { continue };
                    answered = true;
                    call = event["call_id"].as_str().map(String::from);
                    let acts = event["arguments"].as_str().unwrap_or_default().to_string();
                    if tell.send(Ok((*number, acts))).is_err() {
                        return Ok(());
                    }
                }
                "response.done" => {
                    let number = asked.pop_front();
                    let without = !std::mem::take(&mut answered) && event["response"]["status"] != "cancelled";
                    if let Some(number) = number.filter(|_| without) {
                        // Read as acts, it says that the answer is of no use.
                        let _ = tell.send(Ok((number, String::new())));
                    }
                }
                // Too late to cancel: its answer is on its way, or was here.
                "error" if event["error"]["code"] == "response_cancel_not_active" => {}
                "error" => bail!("{}", event["error"]["message"].as_str().unwrap_or("?").to_string()),
                _ => {}
            }
        }
    }
}

fn connect(line: &Line) -> anyhow::Result<Socket> {
    let mut request = format!("{}?model={}", line.url, line.model).into_client_request()?;
    request.headers_mut().insert("authorization", format!("Bearer {}", line.key).parse()?);
    let host = request.uri().host().context("host")?.to_string();
    let port = request.uri().port_u16().unwrap_or(if request.uri().scheme_str() == Some("ws") { 80 } else { 443 });
    let address = (host.as_str(), port).to_socket_addrs()?.next().context("address")?;
    let stream = TcpStream::connect_timeout(&address, CONNECT)?;
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(CONNECT))?;
    // Its error may repeat the request, which holds the key.
    let (socket, _) = tungstenite::client_tls(request, stream).map_err(|err| match err {
        tungstenite::HandshakeError::Failure(tungstenite::Error::Http(answer)) => anyhow!("{}", answer.status()),
        _ => anyhow!("WebSocket"),
    })?;
    Ok(socket)
}

fn wire(socket: &Socket) -> Option<&TcpStream> {
    match socket.get_ref() {
        MaybeTlsStream::Plain(stream) => Some(stream),
        MaybeTlsStream::Rustls(stream) => Some(stream.get_ref()),
        _ => None,
    }
}

fn send(socket: &mut Socket, message: &Value) -> anyhow::Result<()> {
    Ok(socket.send(Message::text(message.to_string()))?)
}

/// What the provider said, if it said something. Never blocks.
fn poll(socket: &mut Socket) -> anyhow::Result<Option<Value>> {
    let still = |socket: &Socket, yes| wire(socket).map_or(Ok(()), |stream| stream.set_nonblocking(yes));
    still(socket, true)?;
    let message = socket.read();
    still(socket, false)?;
    match message {
        Ok(Message::Text(text)) => Ok(Some(serde_json::from_str(text.as_str())?)),
        Ok(Message::Close(_)) => bail!(t!("server.closed")),
        Ok(_) => Ok(Some(Value::Null)),
        Err(tungstenite::Error::Io(err)) if err.kind() == ErrorKind::WouldBlock => Ok(None),
        Err(err) => Err(err.into()),
    }
}

/// Text only, and we say when an order is over.
fn session(model: &str, instructions: &str) -> Value {
    let number = json!({ "type": "integer" });
    let act = json!({
        "type": "object",
        "required": ["do"],
        "properties": {
            "do": { "type": "string", "enum": ["click", "select", "write", "press", "scroll", "open", "search"] },
            "on": number,
            "into": number,
            "text": { "type": "string" },
            "keys": { "type": "string", "enum": KEYS },
            "to": { "type": "string", "enum": ["down", "up"] },
            "app": { "type": "string" },
        },
    });
    let plan = json!({
        "type": "object",
        "required": ["acts"],
        "properties": {
            "acts": { "type": "array", "items": act },
            "done": { "type": "boolean" },
            "say": { "type": "string" },
        },
    });
    json!({
        "type": "session.update",
        "session": {
            "type": "realtime",
            "model": model,
            "output_modalities": ["text"],
            "instructions": instructions,
            "tools": [{ "type": "function", "name": "act", "description": "Works the PC.", "parameters": plan }],
            "tool_choice": "required",
            "audio": { "input": { "format": { "type": "audio/pcm", "rate": RATE }, "turn_detection": null } },
        },
    })
}

#[cfg(test)]
pub mod tests {
    use std::net::TcpListener;
    use std::time::Instant;

    use super::*;

    /// A provider that gives these answers, one per question, and tells what it was sent.
    pub fn provider(answers: Vec<&'static str>) -> (Line, thread::JoinHandle<Vec<Value>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}/realtime", listener.local_addr().unwrap());
        let seen = thread::spawn(move || {
            let mut socket = tungstenite::accept(listener.accept().unwrap().0).unwrap();
            let (mut seen, mut answers) = (Vec::new(), answers.into_iter());
            while let Ok(message) = socket.read() {
                let Message::Text(text) = message else { continue };
                let event: Value = serde_json::from_str(text.as_str()).unwrap();
                if event["type"] == "response.create"
                    && let Some(plan) = answers.next()
                {
                    let acts = json!({
                        "type": "response.function_call_arguments.done", "call_id": "call", "arguments": plan,
                    });
                    let done = json!({ "type": "response.done", "response": { "status": "completed" } });
                    socket.send(Message::text(acts.to_string())).unwrap();
                    socket.send(Message::text(done.to_string())).unwrap();
                }
                seen.push(event);
            }
            seen
        });
        (Line { url, key: "key".into(), model: "model", name: "Test" }, seen)
    }

    fn answer(live: &Live) -> anyhow::Result<String> {
        let start = Instant::now();
        loop {
            match live.try_recv() {
                Some(answer) => return answer,
                None if start.elapsed() > Duration::from_secs(5) => bail!("nothing"),
                None => thread::sleep(TICK),
            }
        }
    }

    #[test]
    fn the_screen_only_goes_with_the_question() {
        let (line, seen) = provider(vec![r#"{"acts":[],"done":false}"#, r#"{"acts":[],"done":true}"#]);
        let mut live = Live::open(line, "Work.".into());
        live.hear(vec![1, -1]);
        live.ask("0 button Envoyer".into());
        assert_eq!(answer(&live).unwrap(), r#"{"acts":[],"done":false}"#);
        live.go_on("1 button Fermer".into());
        assert_eq!(answer(&live).unwrap(), r#"{"acts":[],"done":true}"#);
        drop(live);
        let seen = seen.join().unwrap();
        let kinds: Vec<_> = seen.iter().map(|event| event["type"].as_str().unwrap()).collect();
        let (item, create) = ("conversation.item.create", "response.create");
        let first = ["session.update", "input_audio_buffer.append", "input_audio_buffer.commit", item, create];
        assert_eq!(kinds, [&first[..], &[item, item, create]].concat());
        assert_eq!(seen[1]["audio"], "AQD//w==");
        assert_eq!(seen[3]["item"]["content"][0]["text"], "0 button Envoyer");
        assert_eq!(seen[5]["item"]["call_id"], "call");
    }

    #[test]
    fn a_question_taken_back_gets_no_answer() {
        let (line, _seen) = provider(vec!["first", "second"]);
        let mut live = Live::open(line, String::new());
        live.ask("a".into());
        live.never_mind();
        live.ask("b".into());
        thread::sleep(Duration::from_millis(300));
        assert_eq!(answer(&live).unwrap(), "second");
        assert!(live.try_recv().is_none());
    }

    #[test]
    fn a_provider_that_is_away_is_an_error() {
        let line = Line { url: "ws://127.0.0.1:9/".into(), key: "secret".into(), model: "model", name: "Test" };
        let err = answer(&Live::open(line, String::new())).unwrap_err();
        assert!(!format!("{err:#}").contains("secret"));
    }
}
