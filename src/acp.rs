//! A client of the Agent Client Protocol (agentclientprotocol.com), version 1:
//! JSON-RPC, one message per line, over the agent's standard input and output.
//!
//! Only what a question needs. The agent gets no file, no terminal, and every
//! permission it asks for is refused.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use crate::t;
use anyhow::{Context as _, bail};
use serde_json::{Value, json};

/// The agent answered with an error.
#[derive(Debug)]
pub struct Refusal {
    code: i64,
    message: String,
}

impl Refusal {
    pub fn needs_sign_in(&self) -> bool {
        self.code == -32_000
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Refusal {}

pub struct Agent {
    child: Child,
    input: ChildStdin,
    lines: Receiver<String>,
    calls: u64,
    can: Value,
    /// What it said since its last tool: what comes before is « I'll search… ».
    said: String,
}

/// The agent leaves with us, even in the middle of an answer.
impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A conversation, and what can be chosen in it.
pub struct Session {
    pub id: String,
    options: Value,
}

impl Session {
    /// The values offered for a category (`model`, `thought_level`): (value, name).
    pub fn offers(&self, category: &str) -> Vec<(String, String)> {
        let Some(option) = self.option(category) else { return vec![] };
        let mut offers = Vec::new();
        for entry in option["options"].as_array().into_iter().flatten() {
            // Either a value, or a named group of values.
            let values = entry["options"].as_array().map_or(std::slice::from_ref(entry), Vec::as_slice);
            for one in values {
                if let Some(value) = one["value"].as_str() {
                    offers.push((value.to_string(), one["name"].as_str().unwrap_or(value).to_string()));
                }
            }
        }
        offers
    }

    pub fn current(&self, category: &str) -> Option<&str> {
        self.option(category)?["currentValue"].as_str()
    }

    fn option(&self, category: &str) -> Option<&Value> {
        self.options.as_array()?.iter().find(|o| o["category"] == category)
    }
}

impl Agent {
    pub fn start(mut command: Command, limit: Duration) -> anyhow::Result<Self> {
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        let input = child.stdin.take().context("entrée de l'agent")?;
        let output = child.stdout.take().context("sortie de l'agent")?;
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        let mut agent = Self { child, input, lines, calls: 0, can: Value::Null, said: String::new() };
        let hello = json!({
            "protocolVersion": 1,
            "clientCapabilities": { "fs": { "readTextFile": false, "writeTextFile": false }, "terminal": false },
        });
        agent.can = agent.call("initialize", hello, limit)?["agentCapabilities"].take();
        Ok(agent)
    }

    pub fn open(&mut self, folder: &Path, limit: Duration) -> anyhow::Result<Session> {
        let answer = self.call("session/new", json!({ "cwd": folder, "mcpServers": [] }), limit)?;
        let id = answer["sessionId"].as_str().context(t!("assistant.no_session"))?.to_string();
        Ok(Session { id, options: answer["configOptions"].clone() })
    }

    /// Goes on with a conversation of an earlier process. `None` if it cannot.
    pub fn reopen(&mut self, id: &str, folder: &Path, limit: Duration) -> Option<Session> {
        let method = match &self.can {
            can if can["sessionCapabilities"]["resume"].is_object() => "session/resume",
            can if can["loadSession"] == true => "session/load",
            _ => return None,
        };
        let answer = self.call(method, json!({ "sessionId": id, "cwd": folder, "mcpServers": [] }), limit).ok()?;
        Some(Session { id: id.to_string(), options: answer["configOptions"].clone() })
    }

    /// Chooses a value, if this agent offers it now.
    pub fn choose(
        &mut self,
        session: &mut Session,
        category: &str,
        value: &str,
        limit: Duration,
    ) -> anyhow::Result<bool> {
        if !session.offers(category).iter().any(|(offered, _)| offered == value) {
            return Ok(false);
        }
        if session.current(category) != Some(value) {
            let option = session.option(category).map(|o| o["id"].clone());
            let wish = json!({ "sessionId": session.id, "configId": option, "value": value });
            session.options = self.call("session/set_config_option", wish, limit)?["configOptions"].take();
        }
        Ok(true)
    }

    pub fn ask(&mut self, session: &Session, question: &str, limit: Duration) -> anyhow::Result<String> {
        // Reopening a conversation may have told it all again.
        self.said.clear();
        let prompt = json!({ "sessionId": session.id, "prompt": [{ "type": "text", "text": question }] });
        let answer = self.call("session/prompt", prompt, limit)?;
        match answer["stopReason"].as_str() {
            Some("refusal") => bail!(t!("assistant.refuses")),
            _ if self.said.trim().is_empty() => bail!(t!("assistant.empty")),
            _ => Ok(self.said.trim().to_string()),
        }
    }

    /// Leaves nothing behind in the agent's history, if it can.
    pub fn forget(&mut self, session: &Session, limit: Duration) {
        if self.can["sessionCapabilities"]["delete"].is_object() {
            let _ = self.call("session/delete", json!({ "sessionId": session.id }), limit);
        }
    }

    fn call(&mut self, method: &str, params: Value, limit: Duration) -> anyhow::Result<Value> {
        self.calls += 1;
        let id = self.calls;
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))?;
        let end = Instant::now() + limit;
        loop {
            let line = match self.lines.recv_timeout(end.saturating_duration_since(Instant::now())) {
                Ok(line) => line,
                Err(RecvTimeoutError::Timeout) => bail!(t!("assistant.not_answering")),
                Err(RecvTimeoutError::Disconnected) => bail!(t!("assistant.stopped")),
            };
            let Ok(mut message) = serde_json::from_str::<Value>(&line) else { continue };
            match (message["method"].as_str(), message.get("id").filter(|id| !id.is_null())) {
                (Some(asked), Some(its)) => {
                    let reply = match asked {
                        "session/request_permission" => {
                            json!({ "jsonrpc": "2.0", "id": its, "result": { "outcome": refuse(&message["params"]) } })
                        }
                        _ => json!({
                            "jsonrpc": "2.0", "id": its, "error": { "code": -32_601, "message": "not supported" }
                        }),
                    };
                    self.send(&reply)?;
                }
                (Some("session/update"), None) => self.hear(&message["params"]["update"]),
                (None, Some(its)) if *its == id => {
                    if let Some(error) = message.get("error").filter(|e| !e.is_null()) {
                        bail!(Refusal {
                            code: error["code"].as_i64().unwrap_or_default(),
                            message: error["message"].as_str().unwrap_or(t!("assistant.unknown_error")).to_string(),
                        });
                    }
                    return Ok(message["result"].take());
                }
                _ => {}
            }
        }
    }

    fn hear(&mut self, update: &Value) {
        match update["sessionUpdate"].as_str() {
            Some("agent_message_chunk") => self.said += update["content"]["text"].as_str().unwrap_or_default(),
            Some("tool_call") => self.said.clear(),
            _ => {}
        }
    }

    fn send(&mut self, message: &Value) -> anyhow::Result<()> {
        writeln!(self.input, "{message}").and_then(|()| self.input.flush()).context(t!("assistant.stopped"))
    }
}

fn refuse(request: &Value) -> Value {
    let no = request["options"].as_array().into_iter().flatten().find(|o| o["kind"] == "reject_once");
    match no {
        Some(no) => json!({ "outcome": "selected", "optionId": no["optionId"] }),
        None => json!({ "outcome": "cancelled" }),
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    const LIMIT: Duration = Duration::from_secs(20);

    /// An agent made of a PowerShell script that plays back `answers`, one per
    /// message it receives, and writes what it received to a file.
    pub fn player(name: &str, answers: &[&str]) -> (Command, std::path::PathBuf) {
        let folder = std::env::temp_dir().join(format!("notchvox-acp-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("answers.txt"), answers.join("\n")).unwrap();
        let script = "$in=[Console]::In; foreach ($a in [IO.File]::ReadAllLines(\"$PSScriptRoot\\answers.txt\")) { \
                      $l=$in.ReadLine(); [IO.File]::AppendAllText(\"$PSScriptRoot\\heard.txt\", $l + \"`n\"); \
                      foreach ($m in $a.Split('|')) { [Console]::Out.WriteLine($m) } }";
        std::fs::write(folder.join("agent.ps1"), script).unwrap();
        let mut command = Command::new("powershell");
        command.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"]).arg(folder.join("agent.ps1"));
        (command, folder)
    }

    #[test]
    fn asks_and_refuses_every_permission() {
        let models = r#"[{"id":"m","category":"model","currentValue":"a/1","options":[{"group":"a","name":"A","options":[{"value":"a/1","name":"Un"},{"value":"a/2","name":"Deux"}]}]}]"#;
        let (command, folder) = player(
            "full",
            &[
                r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{}}}"#,
                &format!(r#"{{"jsonrpc":"2.0","id":2,"result":{{"sessionId":"s1","configOptions":{models}}}}}"#),
                &format!(
                    r#"{{"jsonrpc":"2.0","id":3,"result":{{"configOptions":{}}}}}"#,
                    models.replace(r#""currentValue":"a/1""#, r#""currentValue":"a/2""#)
                ),
                concat!(
                    r#"{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Je cherche."}}}}"#,
                    "|",
                    r#"{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"tool_call","toolCallId":"t"}}}"#,
                    "|",
                    r#"{"jsonrpc":"2.0","id":9,"method":"session/request_permission","params":{"options":[{"optionId":"oui","kind":"allow_once"},{"optionId":"non","kind":"reject_once"}]}}"#
                ),
                concat!(
                    r#"{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Il fait"}}}}"#,
                    "|",
                    r#"{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":" doux."}}}}"#,
                    "|",
                    r#"{"jsonrpc":"2.0","id":4,"result":{"stopReason":"end_turn"}}"#
                ),
            ],
        );
        let mut agent = Agent::start(command, LIMIT).unwrap();
        let mut session = agent.open(&folder, LIMIT).unwrap();
        assert_eq!(session.offers("model"), [("a/1".into(), "Un".into()), ("a/2".into(), "Deux".into())]);
        assert!(!agent.choose(&mut session, "model", "inconnu", LIMIT).unwrap());
        assert!(agent.choose(&mut session, "model", "a/2", LIMIT).unwrap());
        assert_eq!(session.current("model"), Some("a/2"));
        assert_eq!(agent.ask(&session, "Quel temps ?", LIMIT).unwrap(), "Il fait doux.");
        drop(agent);
        let heard = std::fs::read_to_string(folder.join("heard.txt")).unwrap();
        let refusal: Value = serde_json::from_str(heard.lines().last().unwrap()).unwrap();
        assert_eq!((&refusal["id"], &refusal["result"]["outcome"]["optionId"]), (&json!(9), &json!("non")));
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn tells_a_sign_in_from_a_silence() {
        let (command, folder) = player(
            "refusal",
            &[
                r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1}}"#,
                r#"{"jsonrpc":"2.0","id":2,"error":{"code":-32000,"message":"auth_required"}}"#,
            ],
        );
        let mut agent = Agent::start(command, LIMIT).unwrap();
        let refused = agent.open(&folder, LIMIT).err().unwrap();
        assert!(refused.downcast_ref::<Refusal>().unwrap().needs_sign_in());
        // It has played everything, and left.
        assert!(agent.open(&folder, LIMIT).err().unwrap().to_string().contains("arrêté"));
        let _ = std::fs::remove_dir_all(folder);
    }
}
