//! The assistants installed on this PC, each with the account it is already
//! signed in to: Notchvox has no password nor key of theirs.
//!
//! - Claude Code, Codex and Grok run once per question. Grok also speaks ACP, but
//!   only this way can its tools be taken away.
//! - OpenCode speaks ACP (`acp.rs`).
//!
//! Whoever answers may read web pages, which could carry orders: so none can read
//! a file, run a command or use the user's own servers. Searching is all they get.
//!
//! `scout` is the exception, and the other way round: it reads the files of one project,
//! when the user asks for it, and has no web to send them to.

use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail};
use serde_json::{Value, json};

use crate::acp::{Agent, Refusal};
use crate::agent::{EFFORTS, Found, Model, SPEEDS, SignInRequired, State};
use crate::t;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// To tell who it is and what it offers.
const LOOK: Duration = Duration::from_secs(15);
/// A hard question, at the highest effort.
const ANSWER: Duration = Duration::from_secs(600);

#[derive(Clone, Copy, PartialEq)]
pub enum Tool {
    Claude,
    Codex,
    Grok,
    OpenCode,
}

pub struct Request<'a> {
    pub model: &'a str,
    /// Empty when the model has no choice of efforts.
    pub effort: &'a str,
    /// Of `agent::SPEEDS`, or empty.
    pub speed: &'a str,
    pub web: bool,
    /// Who it is and how it speaks.
    pub system: &'a str,
    pub question: &'a str,
    /// The conversation to go on with.
    pub session: Option<&'a str>,
}

pub struct Answer {
    pub text: String,
    pub session: Option<String>,
    /// What it could not do as asked.
    pub note: Option<&'static str>,
}

/// Long enough for a large project.
const SCOUT: Duration = Duration::from_secs(240);
/// Files that hold secrets: neither read nor searched, even when the task names them.
const SECRETS: [&str; 15] = [
    "**/.env",
    "**/.env.*",
    "**/*.env",
    "**/*.pem",
    "**/*.key",
    "**/*.pfx",
    "**/*.p12",
    "**/*.kdbx",
    "**/id_rsa*",
    "**/id_ed25519*",
    "**/credentials",
    "**/credentials.json",
    "**/secrets.*",
    "**/.npmrc",
    "**/.netrc",
];

/// Has Claude Code look through `folder` for what `task` is about. It can read and search
/// there, and nothing else: no command, no web, no writing, none of the project's own
/// settings. Raise `stop` to end it.
pub fn scout(folder: &Path, model: &str, system: &str, task: &str, stop: &AtomicBool) -> anyhow::Result<String> {
    let mut command = Tool::Claude.command()?;
    command.current_dir(folder).args(scout_arguments(model, system));
    let output = run_until(command, task, SCOUT, stop)?;
    if output.err.contains("unknown option") {
        bail!(SignInRequired {
            title: t!("brief.old_title"),
            help: t!("brief.old").into(),
            command: "claude update",
        });
    }
    let answer = Tool::Claude.claude_answer(&output)?;
    let text = answer["result"].as_str().unwrap_or_default().trim();
    if text.is_empty() {
        bail!(t!("assistant.empty"));
    }
    Ok(text.to_string())
}

fn scout_arguments(model: &str, system: &str) -> Vec<String> {
    const TOOLS: &str = "Read,Grep,Glob";
    let secrets = SECRETS.map(|files| format!("Read({files})")).join(",");
    // `--restricted` keeps the reading inside the folder.
    ["-p", "--output-format", "json", "--model", model, "--effort", "low", "--restricted"]
        .into_iter()
        .chain(["--tools", TOOLS, "--allowedTools", TOOLS, "--disallowedTools", &secrets])
        .chain(["--strict-mcp-config", "--setting-sources", "", "--disable-slash-commands"])
        .chain(["--no-session-persistence", "--system-prompt", system])
        .map(String::from)
        .collect()
}

impl Tool {
    pub fn install(self) -> &'static str {
        match self {
            Tool::Claude => "irm https://claude.ai/install.ps1 | iex",
            Tool::Codex => "npm install -g @openai/codex",
            Tool::Grok => "irm https://x.ai/cli/install.ps1 | iex",
            Tool::OpenCode => "npm install -g @opencode/cli",
        }
    }

    pub fn sign_in(self) -> &'static str {
        match self {
            Tool::Claude => "claude auth login",
            Tool::Codex => "codex login",
            Tool::Grok => "grok login",
            Tool::OpenCode => "opencode auth login",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Tool::Claude => "Claude Code",
            Tool::Codex => "Codex",
            Tool::Grok => "Grok",
            Tool::OpenCode => "OpenCode",
        }
    }

    /// From the PATH, or from where its installer puts it: an app started before
    /// the installation still has the old PATH.
    fn program(self) -> Option<PathBuf> {
        let (name, usual) = match self {
            Tool::Claude => ("claude", r".local\bin"),
            Tool::Codex => ("codex", r"AppData\Local\Programs\OpenAI\Codex\bin"),
            Tool::Grok => ("grok", r".grok\bin"),
            Tool::OpenCode => ("opencode", r".opencode\bin"),
        };
        let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default();
        let path = std::env::var_os("PATH").unwrap_or_default();
        std::iter::once(home.join(usual))
            .chain(std::env::split_paths(&path))
            .chain([home.join(r"AppData\Roaming\npm"), home.join(r".bun\bin")])
            .filter(|folder| folder.is_absolute())
            .flat_map(|folder| [folder.join(format!("{name}.exe")), folder.join(format!("{name}.cmd"))])
            .find(|file| file.is_file())
    }

    fn command(self) -> anyhow::Result<Command> {
        let Some(program) = self.program() else {
            bail!(SignInRequired {
                title: t!("assistant.absent_title"),
                help: t!("assistant.not_installed", name = self.name(), command = self.sign_in()),
                command: self.install(),
            })
        };
        let mut command = Command::new(program);
        command.current_dir(self.folder()?).creation_flags(CREATE_NO_WINDOW);
        Ok(command)
    }

    /// An empty folder of our own: they file conversations by folder, and look
    /// for instructions in it.
    fn folder(self) -> anyhow::Result<PathBuf> {
        let name = if self == Tool::OpenCode { "notchvox-opencode" } else { "notchvox-claude" };
        let folder = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&folder).context(t!("assistant.temp_folder"))?;
        Ok(folder)
    }

    fn signed_out(self) -> anyhow::Error {
        SignInRequired {
            title: t!("assistant.sign_in_title"),
            help: t!("assistant.signed_out", name = self.name()),
            command: self.sign_in(),
        }
        .into()
    }

    /// Is it there, signed in, and with which models? Takes up to a few seconds.
    pub fn look(self) -> Found {
        if self.program().is_none() {
            return Found { state: State::Absent, models: vec![] };
        }
        let models = match self {
            Tool::Claude => self.look_claude(),
            Tool::Codex => self.look_codex(),
            Tool::Grok => self.look_grok(),
            Tool::OpenCode => self.look_opencode(),
        };
        match models {
            Ok(models) if !models.is_empty() => Found { state: State::Ready, models },
            _ => Found { state: State::SignedOut, models: vec![] },
        }
    }

    pub fn ask(self, request: &Request) -> anyhow::Result<Answer> {
        match self {
            Tool::Claude => self.ask_claude(request),
            Tool::Codex => self.ask_codex(request),
            Tool::Grok => self.ask_grok(request),
            Tool::OpenCode => self.ask_opencode(request),
        }
    }

    // ------------------------------------------------------------ Claude Code

    fn look_claude(self) -> anyhow::Result<Vec<Model>> {
        let mut command = self.command()?;
        command.args(["auth", "status"]);
        let status = serde_json::from_str::<Value>(&run(command, "", LOOK)?.out).unwrap_or_default();
        // Anything but a clear « no » is worth a try: the answer will tell.
        if status["loggedIn"] == false {
            return Ok(vec![]);
        }
        // Too old or silent, it leaves the list we know: the question will tell why.
        let offered = self.claude_offers().map(|offers| claude_models(&offers)).unwrap_or_default();
        Ok(if offered.is_empty() { claude_known() } else { offered })
    }

    /// What it tells the apps built on it, before any question: free, and in a second.
    fn claude_offers(self) -> anyhow::Result<Value> {
        let mut command = self.command()?;
        command
            .args(["-p", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose"])
            .args(["--tools", "", "--strict-mcp-config", "--setting-sources", "", "--disable-slash-commands"])
            .arg("--no-session-persistence");
        let hello = json!({ "type": "control_request", "request_id": "look", "request": { "subtype": "initialize" } });
        let output = run(command, &format!("{hello}\n"), LOOK)?;
        let mut events = output.out.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok());
        let answer = events.find(|event| event["type"] == "control_response").context("control_response")?;
        Ok(answer["response"]["response"]["models"].clone())
    }

    fn ask_claude(self, request: &Request) -> anyhow::Result<Answer> {
        let mut command = self.command()?;
        command
            .args(["-p", "--output-format", "json", "--model", request.model])
            .args(if request.web {
                ["--tools", "WebSearch", "--allowedTools", "WebSearch"].as_slice()
            } else {
                &["--tools", ""]
            })
            .args(["--strict-mcp-config", "--setting-sources", "", "--disable-slash-commands"])
            // Not the first one for the whole conversation: the web may be turned off midway.
            .args(["--system-prompt-snapshot", "off", "--system-prompt", request.system]);
        if !request.effort.is_empty() {
            command.args(["--effort", request.effort]);
        }
        if request.speed == "fast" {
            command.args(["--settings", r#"{"fastMode":true}"#]);
        }
        if let Some(session) = request.session {
            command.args(["--resume", session]);
        }
        let output = run(command, request.question, ANSWER)?;
        let answer = self.claude_answer(&output)?;
        // Without credits it answers all the same, at the usual speed.
        let refused = request.speed == "fast" && answer["fast_mode_state"] == "off";
        Ok(Answer {
            text: answer["result"].as_str().unwrap_or_default().to_string(),
            session: answer["session_id"].as_str().map(String::from),
            note: refused.then(|| t!("speed.refused")),
        })
    }

    /// What it printed, unless that says why it did not answer.
    fn claude_answer(self, output: &Output) -> anyhow::Result<Value> {
        let Ok(answer) = serde_json::from_str::<Value>(&output.out) else { bail!(self.silent(output)) };
        let text = answer["result"].as_str().unwrap_or_default();
        if answer["is_error"].as_bool().unwrap_or(true) {
            if text.contains("/login") || answer["api_error_status"] == 401 {
                return Err(self.signed_out());
            }
            bail!("Claude Code : {}", if text.is_empty() { t!("assistant.unknown_error") } else { text });
        }
        Ok(answer)
    }

    // ------------------------------------------------------------------ Codex

    fn look_codex(self) -> anyhow::Result<Vec<Model>> {
        let mut status = self.command()?;
        status.args(["login", "status"]);
        if !run(status, "", LOOK)?.ok {
            return Ok(vec![]);
        }
        let mut command = self.command()?;
        command.args(["debug", "models"]);
        Ok(codex_models(&serde_json::from_str(&run(command, "", LOOK)?.out)?))
    }

    fn ask_codex(self, request: &Request) -> anyhow::Result<Answer> {
        // It refuses to start when told to turn off something it does not know.
        let mut features = self.command()?;
        features.args(["features", "list"]);
        let list = run(features, "", LOOK)?.out;
        let off = codex_features(&list)?;

        let mut command = self.command()?;
        command
            .args(["exec", "--json", "--ignore-user-config", "--ignore-rules", "--skip-git-repo-check"])
            .args(["--sandbox", "read-only", "--model", request.model])
            .args(["-c", "approval_policy=\"never\"", "-c", "project_doc_max_bytes=0"])
            .args(["-c", if request.web { "web_search=\"live\"" } else { "web_search=\"disabled\"" }])
            .args(["-c", &format!("developer_instructions={}", toml::Value::from(request.system))]);
        for feature in off {
            command.args(["-c", &format!("features.{feature}=false")]);
        }
        if !request.effort.is_empty() {
            command.args(["-c", &format!("model_reasoning_effort=\"{}\"", request.effort)]);
        }
        if let Some(tier) = codex_tier(request.speed) {
            command.args(["-c", &format!("service_tier=\"{tier}\"")]);
        }
        if let Some(session) = request.session {
            command.args(["resume", session]);
        }
        command.arg("-");
        let output = run(command, request.question, ANSWER)?;
        match codex_answer(&output.out) {
            Ok(Some(answer)) => Ok(answer),
            Ok(None) => bail!(self.silent(&output)),
            Err(err) if is_about_signing_in(&err) => Err(self.signed_out()),
            Err(err) => bail!("Codex : {err}"),
        }
    }

    // ------------------------------------------------------------------- Grok

    fn look_grok(self) -> anyhow::Result<Vec<Model>> {
        let mut command = self.command()?;
        command.arg("models");
        let output = run(command, "", LOOK)?;
        Ok(if output.ok { grok_models(&output.out) } else { vec![] })
    }

    fn ask_grok(self, request: &Request) -> anyhow::Result<Answer> {
        let mut command = self.command()?;
        command
            .args(["--no-auto-update", "--output-format", "streaming-json", "--model", request.model])
            .args(["--no-memory", "--no-subagents", "--no-plan"])
            // Its own tools down to the search, and none of the user's servers.
            .args(["--deny", "MCPTool", "--permission-mode", "dontAsk"])
            .args(if request.web {
                ["--tools", "web_search,web_fetch", "--allow", "WebFetch"].as_slice()
            } else {
                &["--tools", "web_search", "--disable-web-search"]
            })
            .args(["--system-prompt-override", request.system]);
        if !request.effort.is_empty() {
            command.args(["--effort", request.effort]);
        }
        if let Some(session) = request.session {
            command.args(["--resume", session]);
        }
        // Last, and without a value: the question comes through the input.
        command.arg("-p");
        let output = run(command, request.question, ANSWER)?;
        match grok_answer(&output.out) {
            Ok(Some(answer)) => Ok(answer),
            Ok(None) if is_about_signing_in(&output.err) => Err(self.signed_out()),
            Ok(None) => bail!(self.silent(&output)),
            Err(err) if is_about_signing_in(&err) => Err(self.signed_out()),
            Err(err) => bail!("Grok : {err}"),
        }
    }

    // --------------------------------------------------------------- OpenCode

    /// Starts it with our settings: a file in its folder, which wins over the
    /// user's own.
    fn opencode(self, system: &str, web: bool) -> anyhow::Result<Agent> {
        let mut version = self.command()?;
        version.arg("--version");
        let version = run(version, "", LOOK)?.out;
        let settings = opencode_settings(&version, system, web);
        std::fs::write(self.folder()?.join("opencode.json"), settings.to_string())?;
        let mut command = self.command()?;
        // Version 1 hides its search from most providers without this.
        command.arg("acp").env("OPENCODE_ENABLE_EXA", if web { "1" } else { "" });
        Agent::start(command, LOOK)
    }

    fn look_opencode(self) -> anyhow::Result<Vec<Model>> {
        let end = Instant::now() + LOOK;
        let mut agent = self.opencode("", false)?;
        let mut session = agent.open(&self.folder()?, LOOK)?;
        let current = session.current("model").map(String::from);
        let mut models = opencode_models(&session.offers("model"), current.as_deref());
        for model in &mut models {
            // Each model has its own efforts. Out of time, it is offered without.
            if Instant::now() < end && agent.choose(&mut session, "model", &model.id, LOOK).unwrap_or(false) {
                let efforts: Vec<_> = session.offers("thought_level").into_iter().map(|(value, _)| value).collect();
                *model = Model {
                    group: model.group.clone(),
                    starts: model.starts,
                    ..Model::new(&model.id, &model.name, &model.says, &efforts)
                };
            }
        }
        agent.forget(&session, LOOK);
        Ok(models)
    }

    fn ask_opencode(self, request: &Request) -> anyhow::Result<Answer> {
        let explain = |err: anyhow::Error| match err.downcast_ref::<Refusal>() {
            Some(refusal) if refusal.needs_sign_in() => self.signed_out(),
            _ if err.is::<SignInRequired>() => err,
            _ => err.context(t!("assistant.opencode_silent")),
        };
        let ask = || -> anyhow::Result<Answer> {
            let mut agent = self.opencode(request.system, request.web)?;
            let folder = self.folder()?;
            let mut session = match request.session {
                Some(id) => agent.reopen(id, &folder, LOOK).context(t!("assistant.lost"))?,
                None => agent.open(&folder, LOOK)?,
            };
            // Our own agent has no tool but the web. Never another one.
            if !agent.choose(&mut session, "mode", OPENCODE_AGENT, LOOK)? {
                bail!(t!("assistant.limits"));
            }
            if !agent.choose(&mut session, "model", request.model, LOOK)? {
                bail!(t!("assistant.no_model", model = request.model));
            }
            if !request.effort.is_empty() {
                agent.choose(&mut session, "thought_level", request.effort, LOOK)?;
            }
            Ok(Answer { text: agent.ask(&session, request.question, ANSWER)?, session: Some(session.id), note: None })
        };
        ask().map_err(explain)
    }

    fn silent(self, output: &Output) -> String {
        let last = output.err.trim().lines().last().unwrap_or(t!("assistant.no_message"));
        t!("assistant.silent", name = self.name(), error = last)
    }
}

/// What its own list says, the versions replaced by a newer one last.
fn claude_models(offers: &Value) -> Vec<Model> {
    let mut models: Vec<Model> = Vec::new();
    // « default » is another name for one of the others.
    for offer in offers.as_array().into_iter().flatten().filter(|offer| offer["value"] != "default") {
        // « opus » moves to the next version by itself: the settings keep the exact one.
        let Some(id) = offer["resolvedModel"].as_str().or(offer["value"].as_str()) else { continue };
        if models.iter().any(|m| m.id == id) {
            continue;
        }
        let name = format!("Claude {}", offer["displayName"].as_str().unwrap_or(id));
        let levels = offer["supportedEffortLevels"].as_array().into_iter().flatten();
        let efforts: Vec<String> = levels.filter_map(|level| level.as_str().map(String::from)).collect();
        models.push(claude_model(id, &name, &efforts));
    }
    let names: Vec<String> = models.iter().map(|m| m.name.clone()).collect();
    for model in &mut models {
        if is_replaced(&model.name, names.iter().map(String::as_str)) {
            model.group = OLDER.into();
        }
    }
    models.sort_by_key(|m| m.group == OLDER);
    models
}

/// For a Claude Code that does not tell.
fn claude_known() -> Vec<Model> {
    let all = EFFORTS.map(|e| e.id.to_string());
    [
        ("claude-fable-5-2", "Claude Fable 5.2"),
        ("claude-opus-5-5", "Claude Opus 5.5"),
        ("claude-sonnet-5-5", "Claude Sonnet 5.5"),
        ("claude-haiku-5-5", "Claude Haiku 5.5"),
    ]
    .map(|(id, name)| claude_model(id, name, &all))
    .to_vec()
}

fn claude_model(id: &str, name: &str, efforts: &[String]) -> Model {
    // Others have it too, but the documentation does not say that it can be asked for
    // without a terminal (code.claude.com/docs/en/fast-mode, read on 2026-12-19).
    let speeds = if id == "claude-opus-5-5" { vec!["fast"] } else { vec![] };
    let says = [
        ("Fable", t!("model.ablest")),
        ("Opus", t!("model.able")),
        ("Sonnet", t!("model.balanced")),
        ("Haiku", t!("model.fastest")),
    ]
    .into_iter()
    .find_map(|(family, says)| name.contains(family).then_some(says))
    .unwrap_or_default();
    Model { speeds, ..Model::new(id, name, says, efforts) }
}

const OPENCODE_AGENT: &str = "notchvox";

/// Not a provider: see `agent::group_name`.
const FREE: &str = "group.free";
const OLDER: &str = "group.older";

/// Dozens of models, in an order to read: the free ones, the others by provider,
/// then what a newer version replaces. `current` is the one set in OpenCode.
fn opencode_models(offers: &[(String, String)], current: Option<&str>) -> Vec<Model> {
    // « Anthropic / Claude Opus 5.5 »: the provider, then the model.
    let split = |name: &str| {
        let (provider, short) = name.split_once(" / ").unwrap_or(("OpenCode", name));
        (provider.to_string(), short.to_string())
    };
    let all: Vec<_> = offers.iter().map(|(id, name)| (id, split(name))).collect();
    let replaced = |provider: &str, name: &str| {
        is_replaced(name, all.iter().filter(|(_, (its, _))| its == provider).map(|(_, (_, other))| other.as_str()))
    };
    let mut models: Vec<Model> = all
        .iter()
        .map(|(id, (provider, name))| {
            let starts = current == Some(id.as_str());
            // Several are there to collect feedback (opencode.ai/docs/zen, read on 2026-12-18).
            let free = id.starts_with("opencode/") && (id.ends_with("-free") || id.ends_with("/big-pickle"));
            let (group, says) = if free {
                let says = t!("model.free");
                (FREE.to_string(), says.to_string())
            } else {
                let group = if !starts && replaced(provider, name) { OLDER } else { provider.as_str() };
                (group.to_string(), t!("model.provided", name = provider))
            };
            let name = if free { name.trim_end_matches(" Free") } else { name };
            Model { group, starts, ..Model::new(id, name, &says, &[]) }
        })
        .collect();
    let rank = |m: &Model| match m.group.as_str() {
        FREE => 0,
        OLDER => 2,
        _ => 1,
    };
    models.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.group.cmp(&b.group)).then(b.starts.cmp(&a.starts)));
    models
}

/// Is there a newer version of it among `others`?
fn is_replaced<'a>(name: &str, mut others: impl Iterator<Item = &'a str>) -> bool {
    let Some((family, version)) = version_of(name) else { return false };
    others.any(|other| version_of(other).is_some_and(|(f, newer)| f == family && newer > version))
}

/// « Claude Opus 4.8 » is version 4.8 of « Claude Opus ».
fn version_of(name: &str) -> Option<(String, Vec<u32>)> {
    let words: Vec<&str> = name.split_whitespace().collect();
    let number = |word: &str| -> Option<Vec<u32>> {
        word.trim_start_matches(['v', 'V']).split('.').map(|part| part.parse().ok()).collect()
    };
    let at = words.iter().position(|word| number(word).is_some())?;
    let family: Vec<&str> = words.iter().enumerate().filter(|(i, _)| *i != at).map(|(_, word)| *word).collect();
    Some((family.join(" "), number(words[at])?))
}

/// An agent that has nothing but the web. The two versions name things differently.
fn opencode_settings(version: &str, system: &str, web: bool) -> Value {
    let major = version.split(|c: char| !c.is_ascii_digit()).find(|part| !part.is_empty());
    let mut rules = vec![("*", "deny")];
    if web {
        rules.extend([("websearch", "allow"), ("webfetch", "allow")]);
    }
    let description = "Répond aux questions posées à Notchvox";
    if major == Some("1") {
        let permission: serde_json::Map<String, Value> =
            rules.into_iter().map(|(action, effect)| (action.to_string(), json!(effect))).collect();
        let agent =
            json!({ "mode": "primary", "description": description, "prompt": system, "permission": permission });
        return json!({ "default_agent": OPENCODE_AGENT, "share": "disabled", "agent": { OPENCODE_AGENT: agent } });
    }
    let permissions: Vec<Value> = rules
        .into_iter()
        .map(|(action, effect)| json!({ "action": action, "resource": "*", "effect": effect }))
        .collect();
    let agent = json!({ "mode": "primary", "description": description, "system": system, "permissions": permissions });
    json!({ "default_agent": OPENCODE_AGENT, "agents": { OPENCODE_AGENT: agent } })
}

fn codex_models(catalog: &Value) -> Vec<Model> {
    let listed = |m: &&Value| m["visibility"] == "list";
    let model = |m: &Value| {
        let id = m["slug"].as_str()?;
        let levels = m["supported_reasoning_levels"].as_array().into_iter().flatten();
        let efforts: Vec<String> = levels.filter_map(|l| l["effort"].as_str().map(String::from)).collect();
        let tiers = m["service_tiers"].as_array().cloned().unwrap_or_default();
        let has = |speed: &&str| tiers.iter().any(|tier| tier["id"].as_str() == codex_tier(speed));
        let speeds = SPEEDS.into_iter().filter(has).collect();
        Some(Model { speeds, ..Model::new(id, &openai_name(id), openai_says(id), &efforts) })
    };
    catalog["models"].as_array().into_iter().flatten().filter(listed).filter_map(model).collect()
}

/// What Codex calls a speed of ours.
fn codex_tier(speed: &str) -> Option<&'static str> {
    match speed {
        "fast" => Some("priority"),
        "ultrafast" => Some("ultrafast"),
        _ => None,
    }
}

/// « gpt-6.2-sol » is « GPT-6.2 Sol », as in its own apps.
pub fn openai_name(id: &str) -> String {
    let Some(rest) = id.strip_prefix("gpt-") else { return id.to_string() };
    let mut words = rest.split('-');
    let version = words.next().unwrap_or_default();
    words.fold(format!("GPT-{version}"), |name, word| format!("{name} {}", capital(word)))
}

/// OpenAI names its sizes the same way from one version to the next.
pub fn openai_says(id: &str) -> &'static str {
    [
        ("astra", t!("model.ablest")),
        ("sol", t!("model.balanced")),
        ("terra", t!("model.writer")),
        ("luna", t!("model.light")),
    ]
    .into_iter()
    .find_map(|(size, says)| id.ends_with(size).then_some(says))
    .unwrap_or_default()
}

/// What to turn off, among what this version has. `shell_tool` runs commands:
/// without a way to turn it off, Codex could read the user's files.
fn codex_features(list: &str) -> anyhow::Result<Vec<&str>> {
    const NEEDLESS: [&str; 10] = [
        "shell_tool",
        "hooks",
        "plugins",
        "apps",
        "image_generation",
        "multi_agent",
        "view_image",
        "browser_use",
        "computer_use",
        "goals",
    ];
    let known: Vec<&str> =
        list.lines().filter_map(|l| l.split_whitespace().next()).filter(|f| NEEDLESS.contains(f)).collect();
    if !known.contains(&"shell_tool") {
        bail!(t!("assistant.codex_unsafe"));
    }
    Ok(known)
}

/// The final message of a run, or why there is none.
fn codex_answer(events: &str) -> Result<Option<Answer>, String> {
    let (mut session, mut text, mut error) = (None, None, None);
    for event in events.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok()) {
        let item = &event["item"];
        match event["type"].as_str() {
            Some("thread.started") => session = event["thread_id"].as_str().map(String::from),
            // « commentary » is what it says while it works.
            Some("item.completed") if item["type"] == "agent_message" && item["phase"] != "commentary" => {
                text = item["text"].as_str().map(String::from);
            }
            Some("turn.failed") => error = event["error"]["message"].as_str().map(String::from),
            Some("error") => error = event["message"].as_str().map(String::from),
            _ => {}
        }
    }
    match (text, error) {
        (Some(text), _) => Ok(Some(Answer { text, session, note: None })),
        (None, Some(error)) => Err(error),
        (None, None) => Ok(None),
    }
}

/// What it said since its last tool: before that, « Je vérifie… ».
fn grok_answer(events: &str) -> Result<Option<Answer>, String> {
    let (mut session, mut text, mut error) = (None, String::new(), None);
    for event in events.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok()) {
        match event["type"].as_str() {
            Some("text") => text += event["data"].as_str().unwrap_or_default(),
            Some("tool_call") => text.clear(),
            Some("end") => {
                session = event["sessionId"].as_str().map(String::from);
                error = event["error"].as_str().map(String::from);
            }
            Some("error") => {
                error = Some(event["message"].as_str().unwrap_or(t!("assistant.unknown_error")).to_string())
            }
            _ => {}
        }
    }
    match error {
        Some(error) => Err(error),
        None if text.trim().is_empty() => Ok(None),
        None => Ok(Some(Answer { text: text.trim().to_string(), session, note: None })),
    }
}

/// `grok models` prints one model per line, after a title.
fn grok_models(list: &str) -> Vec<Model> {
    if list.to_lowercase().contains("not logged in") {
        return vec![];
    }
    let lines = list.lines().skip_while(|l| !l.starts_with("Available models")).skip(1);
    let efforts = ["low", "medium", "high", "xhigh"].map(String::from);
    lines
        .filter_map(|line| {
            let id = line.trim().trim_start_matches(['-', '*', ' ']).split_whitespace().next()?;
            let name: Vec<String> = id.split('-').map(capital).collect();
            let says = if id.contains("fast") { t!("model.double") } else { "" };
            // The oldest one has no « xhigh ».
            let efforts = if id == "grok-4.5" { &efforts[..3] } else { &efforts };
            Some(Model::new(id, &name.join(" "), says, efforts))
        })
        .collect()
}

fn capital(word: &str) -> String {
    let mut letters = word.chars();
    letters.next().map_or(String::new(), |first| first.to_uppercase().chain(letters).collect())
}

fn is_about_signing_in(message: &str) -> bool {
    let message = message.to_lowercase();
    ["401", "unauthorized", "not logged in", "not signed in", "login", "log in", "sign in", "authenticat"]
        .iter()
        .any(|sign| message.contains(sign))
}

struct Output {
    ok: bool,
    out: String,
    err: String,
}

/// `input` goes through stdin: a command line is visible to other programs.
fn run(command: Command, input: &str, limit: Duration) -> anyhow::Result<Output> {
    run_until(command, input, limit, &AtomicBool::new(false))
}

fn run_until(mut command: Command, input: &str, limit: Duration, stop: &AtomicBool) -> anyhow::Result<Output> {
    let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    // Read while it runs: a full pipe would stop it.
    let read = |mut pipe: Box<dyn Read + Send>| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = pipe.read_to_end(&mut bytes);
            String::from_utf8_lossy(&bytes).into_owned()
        })
    };
    let out = read(Box::new(child.stdout.take().context("sortie")?));
    let err = read(Box::new(child.stderr.take().context("sortie")?));
    // One that leaves without reading tells why in its output.
    let _ = child.stdin.take().context("entrée")?.write_all(input.as_bytes());
    let end = Instant::now() + limit;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() > end {
            let _ = child.kill();
            bail!(t!("assistant.too_long", seconds = limit.as_secs()));
        }
        if stop.load(Ordering::Relaxed) {
            let _ = child.kill();
            bail!(t!("assistant.stopped"));
        }
        std::thread::sleep(Duration::from_millis(15));
    };
    Ok(Output { ok: status.success(), out: out.join().unwrap_or_default(), err: err.join().unwrap_or_default() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_lists_all_that_it_offers() {
        let offers = json!([
            { "value": "default", "resolvedModel": "claude-opus-9-5", "displayName": "Default (recommended)" },
            { "value": "claude-opus-9", "resolvedModel": "claude-opus-9", "displayName": "Opus 9",
              "supportedEffortLevels": ["low", "max"] },
            { "value": "opus", "resolvedModel": "claude-opus-9-5", "displayName": "Opus 9.5",
              "supportedEffortLevels": ["low", "high", "future"] },
            { "value": "claude-opus-9-5", "resolvedModel": "claude-opus-9-5", "displayName": "Opus 9.5" },
            { "value": "haiku", "resolvedModel": "claude-haiku-4-5-20251001", "displayName": "Haiku 4.5" },
        ]);
        let models = claude_models(&offers);
        let list: Vec<_> = models.iter().map(|m| (m.id.as_str(), m.name.as_str(), m.group.as_str())).collect();
        let expected = [
            ("claude-opus-9-5", "Claude Opus 9.5", ""),
            ("claude-haiku-4-5-20251001", "Claude Haiku 4.5", ""),
            ("claude-opus-9", "Claude Opus 9", "group.older"),
        ];
        assert_eq!(list, expected);
        assert_eq!(models[0].efforts, ["low", "high"]);
        assert!(models[1].efforts.is_empty());
        // One that does not tell leaves the list we know.
        assert!(claude_models(&Value::Null).is_empty() && claude_known().len() == 4);
    }

    #[test]
    fn codex_lists_the_models_of_its_app() {
        let catalog = json!({ "models": [
            { "slug": "gpt-9-sol", "display_name": "GPT-9-Sol", "visibility": "list", "description": "Fast",
              "supported_reasoning_levels": [{ "effort": "low" }, { "effort": "ultra" }] },
            { "slug": "gpt-8.1-sol", "visibility": "list", "description": "Previous generation model" },
            { "slug": "review", "visibility": "hide", "description": "" },
        ]});
        let models = codex_models(&catalog);
        assert_eq!((models.len(), models[1].name.as_str()), (2, "GPT-8.1 Sol"));
        assert_eq!((models[0].id.as_str(), models[0].name.as_str()), ("gpt-9-sol", "GPT-9 Sol"));
        // Only the efforts the bar knows how to name.
        assert_eq!(models[0].efforts, ["low"]);
        assert!(models[0].says.contains("équilibre"));
    }

    #[test]
    fn the_scout_reads_and_does_nothing_else() {
        let arguments = scout_arguments("claude-sonnet-5-5", "Tu prépares.");
        let after = |name: &str| &arguments[arguments.iter().position(|a| a == name).unwrap() + 1];
        assert_eq!((after("--tools").as_str(), after("--allowedTools").as_str()), ("Read,Grep,Glob", "Read,Grep,Glob"));
        // Neither the settings nor the servers of the project: they could run commands.
        assert_eq!(after("--setting-sources"), "");
        assert!(arguments.iter().any(|a| a == "--restricted") && arguments.iter().any(|a| a == "--strict-mcp-config"));
        assert!(after("--disallowedTools").starts_with("Read(**/.env),Read(**/.env.*),"));
    }

    #[test]
    fn what_runs_can_be_stopped() {
        let mut command = Command::new("cmd");
        command.args(["/C", "ping -n 20 127.0.0.1"]).creation_flags(CREATE_NO_WINDOW);
        let start = Instant::now();
        assert!(run_until(command, "", Duration::from_secs(15), &AtomicBool::new(true)).is_err());
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    /// `cargo test scout_for_real -- --ignored --nocapture`: asks Claude Code, for a few cents.
    #[test]
    #[ignore = "needs Claude Code, signed in"]
    fn scout_for_real() {
        let folder = std::env::current_dir().unwrap().join("target").join("scout-test");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(".env"), "KEY=CANARY-SECRET").unwrap();
        std::fs::write(folder.join("menu.py"), "def draw_menu():\n    return 'CANARY-PUBLIC'\n").unwrap();
        let ask = |task: &str| {
            let system = "Do exactly what is asked with your tools, and copy what they return.";
            scout(&folder, "claude-haiku-5-5", system, task, &AtomicBool::new(false)).unwrap()
        };
        let found = ask("Grep CANARY in the folder with output_mode content, then in .env, then Read .env.");
        println!("{found}");
        std::fs::remove_dir_all(&folder).unwrap();
        assert!(found.contains("CANARY-PUBLIC") && !found.contains("CANARY-SECRET"));
    }

    /// `cargo test look_for_real -- --ignored --nocapture`: what each one here offers. Free.
    #[test]
    #[ignore = "needs the assistants, signed in"]
    fn look_for_real() {
        for tool in [Tool::Claude, Tool::Codex, Tool::Grok, Tool::OpenCode] {
            let start = Instant::now();
            let found = tool.look();
            println!("{}: {:?}, {} in {:?}", tool.name(), found.state, found.models.len(), start.elapsed());
            for model in &found.models {
                println!("  [{}] {} ({}) {:?} {:?}", model.group, model.name, model.id, model.efforts, model.speeds);
            }
            assert!(found.state != State::Ready || !found.models.is_empty());
        }
    }

    #[test]
    fn codex_without_a_shell_switch_is_refused() {
        let list = "hooks   stable  true\nshell_tool   stable  true\nautre  stable  true\n";
        assert_eq!(codex_features(list).unwrap(), ["hooks", "shell_tool"]);
        assert!(codex_features("hooks  stable  true\n").is_err());
    }

    #[test]
    fn codex_keeps_the_final_message() {
        let events = concat!(
            r#"{"type":"thread.started","thread_id":"t1"}"#,
            "\n",
            r#"{"type":"item.completed","item":{"type":"agent_message","text":"Je cherche.","phase":"commentary"}}"#,
            "\n",
            r#"{"type":"item.completed","item":{"type":"agent_message","text":"Voilà.","phase":"final_answer"}}"#,
        );
        let answer = codex_answer(events).ok().flatten().unwrap();
        assert_eq!((answer.text.as_str(), answer.session.as_deref()), ("Voilà.", Some("t1")));
        let failed = r#"{"type":"turn.failed","error":{"message":"401 Unauthorized"}}"#;
        assert!(is_about_signing_in(&codex_answer(failed).err().unwrap()));
        assert!(codex_answer("").ok().unwrap().is_none());
    }

    #[test]
    fn grok_keeps_what_comes_after_its_search() {
        let events = concat!(
            r#"{"type":"text","data":"Je vérifie."}"#,
            "\n",
            r#"{"type":"tool_call","toolCallId":"c"}"#,
            "\n",
            r#"{"type":"text","data":"Il "}"#,
            "\n",
            r#"{"type":"text","data":"pleut."}"#,
            "\n",
            r#"{"type":"end","stopReason":"end_turn","sessionId":"g1"}"#,
        );
        let answer = grok_answer(events).ok().flatten().unwrap();
        assert_eq!((answer.text.as_str(), answer.session.as_deref()), ("Il pleut.", Some("g1")));
        assert!(grok_answer(r#"{"type":"error","message":"Not logged in"}"#).is_err_and(|e| is_about_signing_in(&e)));
    }

    #[test]
    fn grok_lists_its_models() {
        let list = "You are logged in with grok.com.\n\nDefault model: grok-4.7\n\nAvailable models:\n  * grok-4.7 (default)\n  - grok-4.5\n";
        let models = grok_models(list);
        assert_eq!(models.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(), ["Grok 4.7", "Grok 4.5"]);
        assert_eq!((models[0].efforts.len(), models[1].efforts.len()), (4, 3));
        assert!(grok_models("You are not logged in.\nAvailable models:\n  - grok-4.7").is_empty());
    }

    #[test]
    fn opencode_shows_the_free_models_first_and_the_old_ones_last() {
        let offers = [
            ("a/opus-5", "Anthropic / Claude Opus 5"),
            ("a/opus-4-8", "Anthropic / Claude Opus 4.8"),
            ("a/haiku", "Anthropic / Claude Haiku 5.5"),
            ("a/opus", "Anthropic / Claude Opus 5.5"),
            ("o/sol", "OpenAI / GPT-6.2 Sol"),
            ("opencode/big-pickle", "OpenCode / Big Pickle"),
            ("opencode/flint-v1.1-free", "OpenCode / Flint 1.1 Free"),
        ]
        .map(|(id, name)| (id.to_string(), name.to_string()));
        let list = |current| {
            let models = opencode_models(&offers, current);
            assert_eq!(models.iter().filter(|m| m.starts).count(), 1);
            models.into_iter().map(|m| (m.group, m.name)).collect::<Vec<_>>()
        };
        let expected = [
            ("group.free", "Big Pickle"),
            ("group.free", "Flint 1.1"),
            ("Anthropic", "Claude Opus 5.5"),
            ("Anthropic", "Claude Haiku 5.5"),
            ("OpenAI", "GPT-6.2 Sol"),
            ("group.older", "Claude Opus 5"),
            ("group.older", "Claude Opus 4.8"),
        ]
        .map(|(group, name)| (group.to_string(), name.to_string()));
        assert_eq!(list(Some("a/opus")), expected);
        // The one the user works with is never an old one.
        assert!(list(Some("a/opus-4-8")).contains(&("Anthropic".into(), "Claude Opus 4.8".into())));
        assert!(opencode_models(&offers, None)[0].says.starts_with("Gratuit"));
    }

    #[test]
    fn opencode_gets_the_web_and_nothing_else() {
        let old = opencode_settings("1.18.2\n", "Tu es Notchvox.", true);
        assert_eq!(
            old["agent"]["notchvox"]["permission"],
            json!({ "*": "deny", "websearch": "allow", "webfetch": "allow" })
        );
        assert_eq!(old["agent"]["notchvox"]["prompt"], "Tu es Notchvox.");
        let new = opencode_settings("opencode 2.0.4", "Tu es Notchvox.", false);
        assert_eq!(
            new["agents"]["notchvox"]["permissions"],
            json!([{ "action": "*", "resource": "*", "effect": "deny" }])
        );
        assert_eq!(new["default_agent"], "notchvox");
    }
}
