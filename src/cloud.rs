//! Speech-to-text and cleanup by a cloud provider, with the user's own API key.
//!
//! They all follow OpenAI's two routes, `/audio/transcriptions` and
//! `/chat/completions`; `PROVIDERS` holds what differs. Only a key given
//! to Notchvox sends the voice out (see `keys.rs`): one found in the environment
//! was put there for something else. The provider never gets the window title nor the text around
//! the caret, only the app's name.
//!
//! The same key can answer the questions, each provider with its own web search.

use std::sync::LazyLock;
use std::time::Duration;

use anyhow::{Context as _, bail};
use serde_json::{Value, json};

use crate::agent::Source;
use crate::keys;
use crate::live::Line;
use crate::polish::Entry;
use crate::t;

pub struct Provider {
    /// Name in `config.toml` and in the Credential Manager.
    pub id: &'static str,
    pub name: &'static str,
    /// Name of its key in `.env`.
    pub variable: &'static str,
    base: &'static str,
    speech: &'static str,
    /// Form field for the spoken language.
    language: &'static str,
    vocabulary: Vocabulary,
    chat: &'static str,
    /// A model that takes orders by voice and answers with acts: see `live.rs`.
    live: Option<&'static str>,
    /// Extra chat settings, as JSON: these models must not think before a rewrite.
    options: &'static str,
    /// Models for the questions: id, name, what to expect (a key of `locales/`).
    /// For OpenAI, only until it says what the key opens: see `Cloud::models`.
    pub questions: &'static [(&'static str, &'static str, &'static str)],
    /// Of `agent::EFFORTS`, for all these models.
    pub efforts: &'static [&'static str],
}

/// How the provider takes the words of the dictionary.
enum Vocabulary {
    /// Its documentation does not say how to send them.
    Unknown,
    /// One text, as if said just before.
    Prompt,
    /// One form field per word.
    Field(&'static str),
}

/// In order of preference when several have a key. Read from each provider's
/// documentation on 2026-12-18.
pub const PROVIDERS: [Provider; 3] = [
    Provider {
        id: "mistral",
        name: "Mistral",
        variable: "MISTRAL_API_KEY",
        base: "https://api.mistral.ai/v1",
        // Not the newer « Transcribe 3 »: it is a preview, and Mistral's terms
        // let it train on what preview models receive.
        speech: "voxtral-mini-latest",
        language: "language",
        vocabulary: Vocabulary::Unknown,
        chat: "mistral-small-latest",
        live: None,
        options: r#"{"temperature":0}"#,
        questions: &[
            ("mistral-medium-latest", "Mistral Medium", "model.balanced"),
            ("mistral-small-latest", "Mistral Small", "model.light"),
        ],
        efforts: &[],
    },
    Provider {
        id: "groq",
        name: "Groq",
        variable: "GROQ_API_KEY",
        base: "https://api.groq.com/openai/v1",
        speech: "whisper-large-v3-turbo",
        language: "language",
        vocabulary: Vocabulary::Prompt,
        chat: "openai/gpt-oss-20b",
        live: None,
        options: r#"{"temperature":0,"reasoning_effort":"low","include_reasoning":false}"#,
        questions: &[
            ("openai/gpt-oss-120b", "GPT-OSS 120B", "model.abler"),
            ("openai/gpt-oss-20b", "GPT-OSS 20B", "model.fastest"),
        ],
        efforts: &["low", "medium", "high"],
    },
    Provider {
        id: "openai",
        name: "OpenAI",
        variable: "OPENAI_API_KEY",
        base: "https://api.openai.com/v1",
        speech: "gpt-transcribe",
        language: "languages[]",
        vocabulary: Vocabulary::Field("keywords[]"),
        chat: "gpt-6-luna",
        // Its « mini » is no faster, and got 5 orders out of 20 wrong (2026-12-23).
        live: Some("gpt-realtime-2.1"),
        options: r#"{"temperature":0,"reasoning_effort":"none"}"#,
        questions: &[
            ("gpt-6.2-sol", "GPT-6.2 Sol", "model.balanced"),
            ("gpt-6.3-astra", "GPT-6.3 Astra", "model.dearest"),
            ("gpt-6-luna", "GPT-6 Luna", "model.cheapest"),
        ],
        // Through `/responses`, the one route that takes `max`.
        efforts: &["low", "medium", "high", "xhigh", "max"],
    },
];

const CONNECT: Duration = Duration::from_secs(3);
const ANSWER: Duration = Duration::from_secs(25);
/// For a list of models: there is another one to show.
const LIST: Duration = Duration::from_secs(4);
/// A question may take several searches.
const THINK: Duration = Duration::from_secs(180);
const BOUNDARY: &str = "notchvox-5b0c9d27e1f84a36";

/// How to tidy a dictation. The French one is shared with the voice server
/// (`prompts/prompt_fr.txt`): change both. The other is for every other language, and
/// for when the provider guesses it: it follows the conventions of the transcript's own.
const PROMPT_FR: &str = include_str!("prompt_fr.txt");
const PROMPT_EN: &str = include_str!("prompt_en.txt");

/// The system prompt and the words around the app's name, for that spoken language.
fn cleanup(language: &str, entries: &[String], app: &str) -> (String, String) {
    let french = language.trim().to_lowercase().starts_with("fr");
    let list = |none: &str| if entries.is_empty() { none.to_string() } else { entries.join(", ") };
    if french {
        let context =
            if app.is_empty() { String::new() } else { format!("<contexte>\napplication : {app}\n</contexte>\n") };
        (PROMPT_FR.replace("{{DICTIONNAIRE}}", &list("(aucun)")), context)
    } else {
        let context =
            if app.is_empty() { String::new() } else { format!("<context>\napplication: {app}\n</context>\n") };
        (PROMPT_EN.replace("{{DICTIONARY}}", &list("(none)")), context)
    }
}

// No `Debug`: the key must not end up in a log line by accident.
#[derive(Clone)]
pub struct Cloud {
    pub provider: &'static Provider,
    key: String,
    base: String,
}

impl Cloud {
    pub fn new(provider: &'static Provider, key: &str) -> Self {
        Self { provider, key: key.trim().to_string(), base: provider.base.to_string() }
    }

    /// The provider to use for `choice`, the setting of that name: empty for the
    /// first one that has a key, a provider's id, or anything else for our server.
    pub fn pick(choice: &str) -> Option<Self> {
        PROVIDERS
            .iter()
            .filter(|p| choice.is_empty() || p.id == choice)
            .find_map(|p| keys::get(p.id, p.variable).map(|key| Self::new(p, &key)))
    }

    /// Does the provider accept the key?
    pub fn check(&self) -> anyhow::Result<()> {
        let response = agent()
            .get(format!("{}/models", self.base))
            .header("authorization", format!("Bearer {}", self.key))
            .call()
            .with_context(|| t!("cloud.unreachable", name = self.provider.name))?;
        self.read(response).map(|_| ())
    }

    /// Opens the connection while the user speaks: the handshake is done when it counts.
    pub fn warm(&self) {
        let cloud = self.clone();
        std::thread::spawn(move || cloud.check());
    }

    /// The models this key opens for the questions, the newest first. Only OpenAI's
    /// names say enough to tell them from the rest.
    pub fn models(&self) -> anyhow::Result<Vec<String>> {
        if self.provider.id != "openai" {
            return Ok(vec![]);
        }
        let response = waiting(LIST)
            .get(format!("{}/models", self.base))
            .header("authorization", format!("Bearer {}", self.key))
            .call()
            .with_context(|| t!("cloud.unreachable", name = self.provider.name))?;
        Ok(openai_models(&self.read(response)?))
    }

    /// Tries the key, then lets Windows keep it.
    pub fn accept(&self) -> anyhow::Result<()> {
        self.check()?;
        Ok(keys::set(self.provider.id, &self.key)?)
    }

    pub fn transcribe(&self, pcm: &[i16], rate: u32, language: &str, dictionary: &[Entry]) -> anyhow::Result<String> {
        let mut fields = vec![("model", self.provider.speech.to_string())];
        if !language.is_empty() {
            fields.push((self.provider.language, language.to_string()));
        }
        // What to write, not what was heard: « btp crm -> btp-crm » teaches « btp-crm ».
        let words = dictionary.iter().map(|e| e.replacement.as_ref().unwrap_or(&e.term));
        let words: Vec<String> = words.map(|w| w.replace(['<', '>', '\r', '\n'], " ")).take(80).collect();
        match self.provider.vocabulary {
            Vocabulary::Prompt if !words.is_empty() => fields.push(("prompt", words.join(", "))),
            Vocabulary::Field(name) => fields.extend(words.into_iter().map(|w| (name, w))),
            _ => {}
        }
        let response = agent()
            .post(format!("{}/audio/transcriptions", self.base))
            .header("authorization", format!("Bearer {}", self.key))
            .header("content-type", format!("multipart/form-data; boundary={BOUNDARY}"))
            .send(&form(&fields, &wav(pcm, rate))[..])
            .with_context(|| t!("cloud.unreachable", name = self.provider.name))?;
        let answer = self.read(response)?;
        Ok(answer["text"].as_str().context(t!("cloud.no_text"))?.trim().to_string())
    }

    /// Hesitations out, punctuation in. `app` is the name of the focused app, and
    /// `language` the one spoken, as in the settings.
    pub fn clean(&self, raw: &str, app: &str, language: &str, dictionary: &[Entry]) -> anyhow::Result<String> {
        let entries: Vec<String> = dictionary
            .iter()
            .map(|e| e.replacement.as_ref().map_or(e.term.clone(), |to| format!("{} → {to}", e.term)))
            .collect();
        let (system, context) = cleanup(language, &entries, app);
        let mut body: Value = serde_json::from_str(self.provider.options)?;
        body["model"] = json!(self.provider.chat);
        body["messages"] = json!([
            { "role": "system", "content": system },
            { "role": "user", "content": format!("{context}<transcript>{raw}</transcript>") },
        ]);
        let response = agent()
            .post(format!("{}/chat/completions", self.base))
            .header("authorization", format!("Bearer {}", self.key))
            .send_json(&body)
            .with_context(|| t!("cloud.unreachable", name = self.provider.name))?;
        let answer = self.read(response)?;
        let text = answer["choices"][0]["message"]["content"].as_str().context(t!("cloud.no_text"))?;
        Ok(text.trim().trim_start_matches("<transcript>").trim_end_matches("</transcript>").trim().to_string())
    }

    /// Its model that takes orders by voice, if it has one.
    pub fn line(&self) -> Option<Line> {
        let url = format!("{}/realtime", self.base.replacen("http", "ws", 1));
        Some(Line { url, key: self.key.clone(), model: self.provider.live?, name: self.provider.name })
    }

    /// What to do for a spoken order, as JSON: see `order_prompt.txt`.
    pub fn decide(&self, system: &str, order: &str) -> anyhow::Result<String> {
        let mut body: Value = serde_json::from_str(self.provider.options)?;
        body["model"] = json!(self.provider.chat);
        body["response_format"] = json!({ "type": "json_object" });
        body["messages"] =
            json!([{ "role": "system", "content": system }, { "role": "user", "content": order }]);
        let response = agent()
            .post(format!("{}/chat/completions", self.base))
            .header("authorization", format!("Bearer {}", self.key))
            .send_json(&body)
            .with_context(|| t!("cloud.unreachable", name = self.provider.name))?;
        let answer = self.read(response)?;
        Ok(answer["choices"][0]["message"]["content"].as_str().context(t!("cloud.no_text"))?.to_string())
    }

    /// Answers a question, after these `turns` (asked, answered). With `web`, the
    /// provider's own search: each one has its way to ask for it.
    pub fn answer(
        &self,
        model: &str,
        effort: &str,
        web: bool,
        system: &str,
        turns: &[(String, String)],
        question: &str,
    ) -> anyhow::Result<(String, Vec<Source>)> {
        let said = said(turns, question);
        let (route, mut body) = match (self.provider.id, web) {
            ("openai", _) => {
                // Nothing is kept on their side: we tell the conversation each time.
                ("responses", json!({ "model": model, "instructions": system, "input": said, "store": false }))
            }
            ("mistral", true) => (
                "conversations",
                json!({
                    "model": model, "instructions": system, "inputs": said, "store": false, "stream": false,
                    "tools": [{ "type": "web_search" }],
                }),
            ),
            _ => ("chat/completions", json!({ "model": model, "messages": with_system(system, said) })),
        };
        match self.provider.id {
            "openai" => {
                if web {
                    body["tools"] = json!([{ "type": "web_search" }]);
                }
                if !effort.is_empty() {
                    body["reasoning"] = json!({ "effort": effort });
                }
            }
            "groq" => {
                body["include_reasoning"] = json!(false);
                if web {
                    body["tools"] = json!([{ "type": "browser_search" }]);
                }
                if !effort.is_empty() {
                    body["reasoning_effort"] = json!(effort);
                }
            }
            _ => {}
        }
        let response = patient()
            .post(format!("{}/{route}", self.base))
            .header("authorization", format!("Bearer {}", self.key))
            .send_json(&body)
            .with_context(|| t!("cloud.silent", name = self.provider.name))?;
        let (text, sources) = told(&self.read(response)?);
        if text.is_empty() {
            bail!(t!("cloud.empty", name = self.provider.name));
        }
        Ok((text, sources))
    }

    fn read(&self, response: ureq::http::Response<ureq::Body>) -> anyhow::Result<Value> {
        read(self.provider.name, response)
    }
}

/// OpenAI lists everything it sells, about a hundred names: sound, images, dated copies,
/// versions for one trade. Those that answer questions are « gpt-6.2-sol »: a version,
/// then at most one word. Before 5.6 they had other names and other efforts.
fn openai_models(list: &Value) -> Vec<String> {
    const SIZES: [&str; 4] = ["astra", "terra", "sol", "luna"];
    let rank = |id: &str| {
        let mut words = id.strip_prefix("gpt-")?.split('-');
        let (major, minor) = words.next().map(|v| v.split_once('.').unwrap_or((v, "0")))?;
        let version: (u32, u32) = (major.parse().ok()?, minor.parse().ok()?);
        let size = words.next().unwrap_or_default();
        let plain = size.chars().all(|c| c.is_ascii_alphabetic()) && words.next().is_none();
        let place = SIZES.iter().position(|s| *s == size).unwrap_or(SIZES.len());
        (plain && version >= (5, 6)).then_some((std::cmp::Reverse(version), place))
    };
    let ids = list["data"].as_array().into_iter().flatten().filter_map(|model| model["id"].as_str());
    let mut models: Vec<_> = ids.filter_map(|id| Some((rank(id)?, id.to_string()))).collect();
    models.sort();
    models.into_iter().map(|(_, id)| id).collect()
}

/// Is our server there, with a model to answer?
pub fn server_thinks(base: &str) -> bool {
    let health = agent().get(format!("{}/health", base.trim_end_matches('/'))).call();
    let health = health.ok().and_then(|mut answer| answer.body_mut().read_json::<Value>().ok());
    health.is_some_and(|health| matches!(health["llm"].as_str(), Some(llm) if llm != "error"))
}

/// The question for our own server, which needs no key.
pub fn ask_server(base: &str, system: &str, turns: &[(String, String)], question: &str) -> anyhow::Result<String> {
    let response = patient()
        .post(format!("{}/v1/chat/completions", base.trim_end_matches('/')))
        .send_json(json!({ "messages": with_system(system, said(turns, question)) }))
        .context(t!("server.questions_unreachable"))?;
    if response.status() == 404 {
        bail!(t!("server.too_old"));
    }
    let (text, _) = told(&read(t!("server.yours_title"), response)?);
    if text.is_empty() {
        bail!(t!("server.empty"));
    }
    Ok(text)
}

fn said(turns: &[(String, String)], question: &str) -> Vec<Value> {
    let say = |role: &str, text: &str| json!({ "role": role, "content": text });
    let past = turns.iter().flat_map(|(asked, answered)| [say("user", asked), say("assistant", answered)]);
    past.chain([say("user", question)]).collect()
}

fn with_system(system: &str, mut said: Vec<Value>) -> Vec<Value> {
    said.insert(0, json!({ "role": "system", "content": system }));
    said
}

/// The text and the sources of an answer, from any of the three shapes.
fn told(answer: &Value) -> (String, Vec<Source>) {
    let mut text = String::new();
    let mut sources: Vec<Source> = Vec::new();
    let mut cite = |from: &Value| {
        if let (Some(title), Some(url)) = (from["title"].as_str(), from["url"].as_str())
            && !sources.iter().any(|s| s.url == url)
        {
            sources.push(Source { title: title.to_string(), url: url.to_string() });
        }
    };
    let chat = &answer["choices"][0]["message"]["content"];
    // OpenAI's « output » and Mistral's « outputs » mix messages with searches.
    let outputs = answer["output"].as_array().or(answer["outputs"].as_array());
    let messages = outputs.into_iter().flatten().filter(|o| o["type"] == "message" || o["type"] == "message.output");
    for content in messages.map(|message| &message["content"]).chain([chat]) {
        if let Some(whole) = content.as_str() {
            text += whole;
        }
        for part in content.as_array().into_iter().flatten() {
            text += part["text"].as_str().unwrap_or_default();
            part["annotations"].as_array().into_iter().flatten().for_each(&mut cite);
            cite(part);
        }
    }
    (without_marks(text.trim()), sources)
}

/// Groq's models leave marks such as « 【3†L12-L15】 » where they used a page.
fn without_marks(text: &str) -> String {
    let mut clean = String::with_capacity(text.len());
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('【') {
        let Some((_, next)) = after.split_once('】') else { break };
        clean += before.trim_end_matches(' ');
        rest = next;
    }
    clean + rest
}

fn read(name: &str, mut response: ureq::http::Response<ureq::Body>) -> anyhow::Result<Value> {
    let status = response.status();
    let body = response.body_mut().read_json::<Value>().unwrap_or_default();
    match status.as_u16() {
        200..=299 => Ok(body),
        401 | 403 => bail!(t!("cloud.refused", name = name)),
        402 | 429 => bail!(t!("cloud.quota", name = name)),
        code => {
            let said = body["error"]["message"]
                .as_str()
                .or(body["message"].as_str())
                .or(body["detail"].as_str())
                .unwrap_or_default();
            bail!(t!("cloud.error", name = name, code = code, said = said))
        }
    }
}

/// One for all: a connection that is still open saves the next request its handshake.
fn agent() -> ureq::Agent {
    static AGENT: LazyLock<ureq::Agent> = LazyLock::new(|| waiting(ANSWER));
    AGENT.clone()
}

fn patient() -> ureq::Agent {
    waiting(THINK)
}

fn waiting(limit: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(CONNECT))
        .timeout_global(Some(limit))
        .http_status_as_error(false)
        .build()
        .into()
}

fn form(fields: &[(&str, String)], wav: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(wav.len() + 1024);
    for (name, value) in fields {
        body.extend(
            format!("--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").as_bytes(),
        );
    }
    body.extend(
        format!(
            "--{BOUNDARY}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"voix.wav\"\r\n\
             Content-Type: audio/wav\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend(wav);
    body.extend(format!("\r\n--{BOUNDARY}--\r\n").as_bytes());
    body
}

/// A mono 16-bit WAV file.
pub fn wav(pcm: &[i16], rate: u32) -> Vec<u8> {
    let size = (pcm.len() * 2) as u32;
    let mut wav = Vec::with_capacity(44 + size as usize);
    wav.extend(b"RIFF");
    wav.extend((36 + size).to_le_bytes());
    wav.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    wav.extend(rate.to_le_bytes());
    wav.extend((rate * 2).to_le_bytes());
    wav.extend(b"\x02\0\x10\0data");
    wav.extend(size.to_le_bytes());
    wav.extend(pcm.iter().flat_map(|s| s.to_le_bytes()));
    wav
}

/// Same rule as the server's: a text that already reads well is left alone,
/// which is faster and cannot spoil it.
pub fn needs_cleanup(text: &str) -> bool {
    const SIGNS: &str = "euh|heu|hmm|hum|ben|bah|voilà|du coup|en fait|genre|tu vois|non attends|enfin|pardon|\
        je voulais dire|plutôt|dix|onze|douze|treize|quatorze|quinze|seize|vingt|trente|quarante|cinquante|soixante|\
        cent|mille|point|point virgule|deux points|virgule|nouveau paragraphe|à la ligne|premièrement|deuxièmement|\
        troisièmement|primo|secundo|tiret";
    // The same signs in English: hesitations, corrections, numbers in words, dictated signs.
    const SIGNS_EN: &str = "um|uh|er|erm|you know|i mean|no wait|scratch that|sorry|actually|ten|eleven|twelve|\
        thirteen|fourteen|fifteen|sixteen|twenty|thirty|forty|fifty|sixty|hundred|thousand|period|full stop|comma|\
        question mark|exclamation mark|semicolon|colon|new paragraph|new line|firstly|secondly|thirdly|first of all|dash";
    let words: Vec<String> =
        text.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(String::from).collect();
    let spaced = format!(" {} ", words.join(" "));
    let said = |signs: &str| signs.split('|').any(|sign| spaced.contains(&format!(" {} ", sign.trim())));
    words.len() >= 3 && (said(SIGNS) || said(SIGNS_EN))
}

#[cfg(test)]
pub mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    use super::*;

    /// Answers each request with the next `(status, body)`. Returns the requests.
    pub fn provider(answers: Vec<(u16, &'static str)>) -> (Cloud, thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut cloud = Cloud::new(&PROVIDERS[2], " secret-key\n");
        cloud.base = format!("http://{}", listener.local_addr().unwrap());
        let seen = thread::spawn(move || {
            let mut seen = Vec::new();
            for (status, body) in answers {
                let (mut stream, _) = listener.accept().unwrap();
                let (mut request, mut chunk) = (Vec::new(), [0; 65_536]);
                loop {
                    let n = stream.read(&mut chunk).unwrap();
                    request.extend(&chunk[..n]);
                    let text = String::from_utf8_lossy(&request);
                    let Some(end) = text.find("\r\n\r\n") else { continue };
                    let head = text[..end].to_lowercase();
                    let length = head.split("content-length: ").nth(1).and_then(|l| l.lines().next()?.parse().ok());
                    let start = request.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
                    if n == 0 || request.len() - start >= length.unwrap_or(0) {
                        break;
                    }
                }
                let answer = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(answer.as_bytes()).unwrap();
                seen.push(String::from_utf8_lossy(&request).into_owned());
            }
            seen
        });
        (cloud, seen)
    }

    fn dictionary() -> Vec<Entry> {
        crate::polish::parse_dictionary("Chloé\nbtp crm -> btp-crm")
    }

    #[test]
    fn sends_the_sound_the_language_and_the_words() {
        let (cloud, seen) = provider(vec![(200, r#"{"text":" Bonjour Chloé. "}"#)]);
        assert_eq!(cloud.transcribe(&[1; 1_600], 16_000, "fr", &dictionary()).unwrap(), "Bonjour Chloé.");
        let request = &seen.join().unwrap()[0];
        assert!(request.starts_with("POST /audio/transcriptions "));
        assert!(request.to_lowercase().contains("authorization: bearer secret-key\r\n"));
        for part in [
            "name=\"model\"\r\n\r\ngpt-transcribe\r\n",
            "name=\"languages[]\"\r\n\r\nfr\r\n",
            "name=\"keywords[]\"\r\n\r\nChloé\r\n",
            "name=\"keywords[]\"\r\n\r\nbtp-crm\r\n",
            "filename=\"voix.wav\"\r\nContent-Type: audio/wav\r\n\r\nRIFF",
        ] {
            assert!(request.contains(part), "{part}");
        }
    }

    #[test]
    fn cleans_without_private_context() {
        let (cloud, seen) = provider(vec![(200, r#"{"choices":[{"message":{"content":"Merci Chloé."}}]}"#)]);
        assert_eq!(cloud.clean("euh merci Cloé", "slack.exe", "fr", &dictionary()).unwrap(), "Merci Chloé.");
        let requests = seen.join().unwrap();
        let body: Value = serde_json::from_str(requests[0].split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!((body["model"].as_str(), body["reasoning_effort"].as_str()), (Some("gpt-6-luna"), Some("none")));
        let system = body["messages"][0]["content"].as_str().unwrap();
        assert!(system.contains("Chloé, btp crm → btp-crm") && !system.contains("{{"));
        assert_eq!(
            body["messages"][1]["content"],
            "<contexte>\napplication : slack.exe\n</contexte>\n<transcript>euh merci Cloé</transcript>"
        );
    }

    #[test]
    fn another_language_is_tidied_in_its_own_way() {
        let (system, context) = cleanup("en", &["Chloe".to_string()], "slack.exe");
        assert!(system.starts_with("You are the cleanup engine") && system.trim_end().ends_with("Chloe"));
        assert_eq!(context, "<context>\napplication: slack.exe\n</context>\n");
        // Guessed by the provider, or any other language: the prompt that takes no side.
        assert!(cleanup("", &[], "").0.trim_end().ends_with("(none)") && cleanup("de", &[], "").1.is_empty());
        assert!(cleanup("fr-FR", &[], "").0.trim_end().ends_with("(aucun)"));
        assert!(needs_cleanup("um so can you send it") && needs_cleanup("see you Friday at ten period"));
        assert!(!needs_cleanup("Can you send me the report?"));
    }

    #[test]
    fn refusals_are_explained_without_the_key() {
        let (cloud, _seen) = provider(vec![
            (401, r#"{"error":{"message":"Incorrect API key provided: secret-key"}}"#),
            (429, "{}"),
            (500, r#"{"message":"boom"}"#),
        ]);
        let messages: Vec<String> = (0..3).map(|_| cloud.check().unwrap_err().to_string()).collect();
        assert!(messages[0].contains("refuse ta clé") && !messages[0].contains("secret-key"));
        assert!(messages[1].contains("quota"));
        assert!(messages[2].contains("500 boom"));
    }

    #[test]
    fn a_key_lists_the_models_that_answer_questions() {
        let (cloud, _seen) = provider(vec![(
            200,
            r#"{"data":[{"id":"gpt-live-1.2"},{"id":"gpt-6-luna"},{"id":"gpt-6.2-sol"},{"id":"gpt-6.3-astra-healthcare"},{"id":"gpt-6.3-astra"},{"id":"gpt-5.5"},{"id":"gpt-image-2"},{"id":"gpt-5.6-sol"},{"id":"gpt-6.2-astra"},{"id":"gpt-6.2-sol-2026-11-02"},{"id":"whisper-1"},{"id":"gpt-10"}]}"#,
        )]);
        let models = cloud.models().unwrap();
        assert_eq!(models, ["gpt-10", "gpt-6.3-astra", "gpt-6.2-astra", "gpt-6.2-sol", "gpt-6-luna", "gpt-5.6-sol"]);
    }

    #[test]
    fn questions_search_the_web_and_bring_sources() {
        let (cloud, seen) = provider(vec![(
            200,
            r#"{"output":[{"type":"web_search_call"},{"type":"message","content":[{"type":"output_text","text":"Il pleut.","annotations":[{"type":"url_citation","title":"Météo","url":"https://a.fr"},{"type":"url_citation","title":"Météo","url":"https://a.fr"}]}]}]}"#,
        )]);
        let turns = [("Bonjour".to_string(), "Salut".to_string())];
        let (text, sources) = cloud.answer("gpt-6.2-sol", "low", true, "Tu es Notchvox.", &turns, "Météo ?").unwrap();
        assert_eq!((text.as_str(), sources.len()), ("Il pleut.", 1));
        let requests = seen.join().unwrap();
        assert!(requests[0].starts_with("POST /responses "));
        let body: Value = serde_json::from_str(requests[0].split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!((&body["tools"][0]["type"], &body["reasoning"]["effort"]), (&json!("web_search"), &json!("low")));
        assert_eq!((body["input"].as_array().unwrap().len(), &body["store"]), (3, &json!(false)));
    }

    #[test]
    fn reads_the_other_shapes() {
        let mistral = json!({ "outputs": [{ "type": "tool.execution" }, { "type": "message.output", "content": [
            { "type": "text", "text": "L'Espagne" },
            { "type": "tool_reference", "title": "Marca", "url": "https://m.es" },
            { "type": "text", "text": "." },
        ]}]});
        let source = Source { title: "Marca".into(), url: "https://m.es".into() };
        assert_eq!(told(&mistral), ("L'Espagne.".to_string(), vec![source]));
        let groq = json!({ "choices": [{ "message": { "content": "Il pleut 【1†L3-L4】. Demain aussi." } }] });
        assert_eq!(told(&groq), ("Il pleut. Demain aussi.".to_string(), vec![]));
    }

    #[test]
    fn our_server_answers_or_says_it_is_too_old() {
        let (cloud, seen) = provider(vec![
            (200, r#"{"llm":"openai_compat"}"#),
            (200, r#"{"choices":[{"message":{"content":"Bonjour."}}]}"#),
            (404, "{}"),
        ]);
        assert!(server_thinks(&cloud.base));
        assert_eq!(ask_server(&cloud.base, "Tu es Notchvox.", &[], "Salut").unwrap(), "Bonjour.");
        assert!(ask_server(&cloud.base, "", &[], "Salut").unwrap_err().to_string().contains("make up"));
        let requests = seen.join().unwrap();
        assert!(requests[1].starts_with("POST /v1/chat/completions ") && !requests[1].contains("uthorization"));
    }

    #[test]
    fn every_provider_has_valid_settings() {
        for provider in &PROVIDERS {
            assert!(serde_json::from_str::<Value>(provider.options).unwrap().is_object(), "{}", provider.id);
            assert!(provider.base.starts_with("https://"));
        }
    }

    #[test]
    fn only_untidy_texts_are_cleaned() {
        assert!(needs_cleanup("Euh, merci Chloé, à demain."));
        assert!(needs_cleanup("On se voit jeudi, non attends, vendredi."));
        assert!(!needs_cleanup("Fais une recherche web sur l'actualité IA."));
        assert!(!needs_cleanup("Le centime est petit."));
        assert!(!needs_cleanup("euh oui"));
    }
}
