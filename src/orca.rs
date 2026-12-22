//! Writes straight into an agent that runs in Orca, on this PC or on a paired
//! server, through the command line Orca ships: no focus, no clipboard, and Orca
//! may stay behind other windows.
//!
//! Orca takes the text as an argument, so programs of this Windows session can see
//! it go by. It is on its way to an agent's screen anyway.

use std::collections::HashMap;
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::RwLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail};
use serde_json::Value;

use crate::t;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// It takes 0.7 s when all is well.
const LIMIT: Duration = Duration::from_secs(8);

/// A paired server.
#[derive(Clone, Debug, PartialEq)]
struct Server {
    id: String,
    /// As the user calls it in Orca.
    name: String,
}

/// An agent in one of Orca's terminals.
#[derive(Clone, Debug, PartialEq)]
pub struct Agent {
    /// Where it runs. `None` on this PC.
    server: Option<Server>,
    /// Orca's name for the terminal. Gone once the terminal is closed.
    handle: String,
    /// « Claude »
    pub name: String,
    /// As Orca calls it.
    pub project: String,
    branch: String,
    /// The whole path, on the machine it runs on.
    folder: String,
    /// What it works on: the title of its terminal. Empty when it has none.
    about: String,
}

impl Agent {
    /// The project first: it is what tells two agents apart.
    pub fn label(&self) -> String {
        if self.project.is_empty() { self.title().into() } else { format!("{}, {}", self.project, self.title()) }
    }

    pub fn title(&self) -> &str {
        if self.about.is_empty() { &self.name } else { &self.about }
    }

    /// « Claude sur dev, branche main »
    pub fn details(&self) -> String {
        let name = match &self.server {
            Some(server) => t!("orca.on_server", name = self.name, server = server.name),
            None => self.name.clone(),
        };
        if self.branch.is_empty() { name } else { t!("orca.on_branch", name = name, branch = self.branch) }
    }

    /// « hemet · dev », and the project alone on this PC.
    pub fn place(&self) -> String {
        let server = self.server.as_ref().map_or("", |server| &server.name);
        [self.project.as_str(), server].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" · ")
    }

    /// What Orca writes above its terminal contains its title.
    pub fn is_titled(&self, shown: &str) -> bool {
        !self.about.is_empty() && shown.contains(&self.about)
    }

    #[cfg(test)]
    pub fn called(title: &str) -> Self {
        Self {
            server: None,
            handle: "t".into(),
            name: "Claude".into(),
            project: "site".into(),
            branch: "main".into(),
            folder: String::new(),
            about: title.into(),
        }
    }

    /// Where it works, when that is on this PC.
    pub fn folder(&self) -> Option<PathBuf> {
        (self.server.is_none() && !self.folder.is_empty()).then(|| PathBuf::from(&self.folder))
    }

    /// The same terminal. Agents change their title as they work.
    pub fn is(&self, other: &Self) -> bool {
        self.handle == other.handle && self.server == other.server
    }
}

static FOUND: RwLock<Vec<Agent>> = RwLock::new(Vec::new());
static LOOKED: AtomicBool = AtomicBool::new(false);

/// As of the last look.
pub fn found() -> Vec<Agent> {
    FOUND.read().map(|found| found.clone()).unwrap_or_default()
}

/// Somebody has looked: an empty list means that there is no agent.
pub fn looked() -> bool {
    LOOKED.load(Ordering::Relaxed)
}

pub fn installed() -> bool {
    program().is_some()
}

/// Looks on this PC and on every paired server, at once. Takes a second or two.
pub fn look() {
    let Ok(hosts) = run(None, &["host", "list"]) else { return };
    let servers = servers(&hosts);
    let lists: Vec<Vec<Agent>> = std::thread::scope(|scope| {
        let looks: Vec<_> = std::iter::once(None)
            .chain(servers.iter().map(Some))
            .map(|server| scope.spawn(move || look_on(server)))
            .collect();
        looks.into_iter().map(|look| look.join().unwrap_or_default()).collect()
    });
    if let Ok(mut found) = FOUND.write() {
        *found = lists.concat();
    }
    LOOKED.store(true, Ordering::Relaxed);
}

/// Those of this PC, right now, in about a second: a server that is away takes much longer
/// to say nothing.
pub fn here() -> Vec<Agent> {
    if installed() { look_on(None) } else { vec![] }
}

fn look_on(server: Option<&Server>) -> Vec<Agent> {
    let ask = |list: &'static [&'static str]| run(server, list).unwrap_or_default();
    std::thread::scope(|scope| {
        let places = scope.spawn(|| ask(&["worktree", "list"]));
        let projects = scope.spawn(|| ask(&["project", "list"]));
        let terminals = ask(&["terminal", "list"]);
        let (places, projects) = (places.join(), projects.join());
        let names = names(&places.unwrap_or_default(), &projects.unwrap_or_default());
        agents(&terminals, server, &names)
    })
}

/// Types `text` where the agent takes its messages, and sends it if asked to.
pub fn write(agent: &Agent, text: &str, send: bool) -> anyhow::Result<()> {
    let text = payload(text, send);
    let mut arguments = vec!["terminal", "send", "--terminal", &agent.handle, "--text", &text];
    if send {
        arguments.push("--enter");
    }
    run(agent.server.as_ref(), &arguments).map(|_| ())
}

/// Presses Enter for what is already typed there.
pub fn send(agent: &Agent) -> anyhow::Result<()> {
    run(agent.server.as_ref(), &["terminal", "send", "--terminal", &agent.handle, "--enter"]).map(|_| ())
}

/// A new line must not send the first half of the text. With Enter, Orca sees to
/// it; without, the text is marked as pasted, which agents' terminals understand.
fn payload(text: &str, send: bool) -> String {
    // No other control character may reach a terminal.
    let text: String = text.replace("\r\n", "\n").chars().filter(|c| *c == '\n' || !c.is_control()).collect();
    if !send && text.contains('\n') {
        return format!("\x1b[200~{text}\x1b[201~");
    }
    // Not to be taken for an option.
    if text.starts_with('-') { format!(" {text}") } else { text }
}

fn servers(hosts: &Value) -> Vec<Server> {
    let server = |host: &Value| {
        let id = host["id"].as_str()?;
        Some(Server { id: id.into(), name: host["name"].as_str().unwrap_or(id).into() })
    };
    let hosts = hosts["hosts"].as_array().into_iter().flatten();
    hosts.filter(|h| h["kind"] == "environment").filter_map(server).collect()
}

/// The project of each place Orca works in. A copy made for a branch has a folder of
/// another name, so the folder alone does not tell.
fn names(places: &Value, projects: &Value) -> HashMap<String, String> {
    let all = |list: &Value, of: &str| list[of].as_array().cloned().unwrap_or_default();
    let text = |value: &Value| value.as_str().map(String::from);
    let projects: HashMap<String, String> =
        all(projects, "projects").iter().filter_map(|p| Some((text(&p["id"])?, text(&p["displayName"])?))).collect();
    let name = |place: &Value| Some((text(&place["id"])?, projects.get(place["projectId"].as_str()?)?.clone()));
    all(places, "worktrees").iter().filter_map(name).collect()
}

fn agents(list: &Value, server: Option<&Server>, projects: &HashMap<String, String>) -> Vec<Agent> {
    let agent = |terminal: &Value| {
        // A plain shell has none: a sentence typed there would be a command.
        let kind = terminal["agentIdentity"].as_str().filter(|kind| !kind.is_empty())?;
        if terminal["writable"] != true || terminal["connected"] != true || terminal["orphaned"] == true {
            return None;
        }
        let mut letters = kind.chars();
        let name = letters.next().map(|first| first.to_uppercase().chain(letters).collect())?;
        let title = terminal["title"].as_str().map(str::trim).unwrap_or_default();
        // « claude », or « Claude Code », says nothing more.
        let says_nothing = title.eq_ignore_ascii_case(kind) || title.eq_ignore_ascii_case(&format!("{kind} code"));
        let path = terminal["worktreePath"].as_str().unwrap_or_default().trim_end_matches(['/', '\\']);
        let folder = path.rsplit(['/', '\\']).next().unwrap_or_default();
        let project = terminal["worktreeId"].as_str().and_then(|id| projects.get(id));
        Some(Agent {
            server: server.cloned(),
            handle: terminal["handle"].as_str()?.into(),
            name,
            project: project.map_or(folder, String::as_str).to_string(),
            branch: terminal["branch"].as_str().unwrap_or_default().trim_start_matches("refs/heads/").to_string(),
            folder: path.to_string(),
            about: if says_nothing { String::new() } else { title.to_string() },
        })
    };
    let mut agents: Vec<Agent> = list["terminals"].as_array().into_iter().flatten().filter_map(agent).collect();
    // One project after the other, in Orca's order within each.
    agents.sort_by(|a, b| a.project.cmp(&b.project));
    agents
}

/// Where its installer puts it. `orca` is in the PATH of its own terminals only.
fn program() -> Option<PathBuf> {
    let apps = PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Programs");
    Some(apps.join(r"orca\resources\bin\orca.exe")).filter(|file| file.is_file())
}

/// Runs one command of Orca's, and returns its `result`.
fn run(server: Option<&Server>, arguments: &[&str]) -> anyhow::Result<Value> {
    let mut command = Command::new(program().context(t!("orca.missing"))?);
    command.args(arguments).arg("--json");
    if let Some(server) = server {
        command.args(["--environment", &server.id]);
    }
    // Its answer is small: the pipe holds it until the end.
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .context(t!("orca.missing"))?;
    let mut output = child.stdout.take().context(t!("orca.silent"))?;
    let reader = std::thread::spawn(move || {
        let mut text = Vec::new();
        let _ = output.read_to_end(&mut text);
        text
    });
    let end = Instant::now() + LIMIT;
    while child.try_wait()?.is_none() {
        if Instant::now() > end {
            let _ = child.kill();
            bail!(t!("orca.silent"));
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    let answer: Value = serde_json::from_slice(&reader.join().unwrap_or_default()).context(t!("orca.silent"))?;
    result(answer)
}

fn result(mut answer: Value) -> anyhow::Result<Value> {
    if answer["ok"] == true {
        return Ok(answer["result"].take());
    }
    match answer["error"]["message"].as_str() {
        Some(message) => bail!("Orca : {message}"),
        None => bail!(t!("orca.silent")),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn lists_the_agents_by_project_and_leaves_the_shells() {
        let terminal = |handle: &str, kind: Value, title: &str, place: &str| {
            json!({
                "handle": handle, "agentIdentity": kind, "title": title, "connected": true, "writable": true,
                "orphaned": false, "branch": "refs/heads/main", "worktreeId": place,
                "worktreePath": format!("/home/ada/lab/{place}"),
            })
        };
        let mut shell = terminal("t2", Value::Null, "npm run dev", "a");
        shell.as_object_mut().unwrap().remove("agentIdentity");
        let mut gone = terminal("t4", json!("codex"), "", "a");
        gone["connected"] = json!(false);
        let list = json!({ "terminals": [
            terminal("t1", json!("claude"), " Page d'accueil ", "site"), shell,
            terminal("t3", json!("claude"), "Claude Code", "fix-menu"), gone,
        ]});
        let places = json!({ "worktrees": [{ "id": "fix-menu", "projectId": "p1" }, { "id": "x", "projectId": "?" }] });
        let projects = json!({ "projects": [{ "id": "p1", "displayName": "opentrack" }] });
        let dev = Server { id: "e1".into(), name: "dev".into() };
        let found = agents(&list, Some(&dev), &names(&places, &projects));
        // The copy « fix-menu » belongs to opentrack. A place Orca does not name keeps its folder.
        assert_eq!(found.iter().map(Agent::label).collect::<Vec<_>>(), ["opentrack, Claude", "site, Page d'accueil"]);
        // A server is called by its name, never by its number.
        assert_eq!(found[0].details(), "Claude sur dev, branche main");
        assert_eq!(found[0].place(), "opentrack · dev");
        // On a server, its folder is not one of this PC.
        assert_eq!(found[0].folder(), None);
        let here = agents(&list, None, &HashMap::new());
        assert_eq!((here[0].details(), here[0].place()), ("Claude, branche main".into(), "fix-menu".into()));
        assert_eq!(here[0].folder(), Some(PathBuf::from("/home/ada/lab/fix-menu")));
        let renamed = Agent { about: "Autre chose".into(), ..found[0].clone() };
        assert!(renamed.is(&found[0]) && !renamed.is(&found[1]));

        let hosts = json!({ "hosts": [{ "kind": "local", "id": "local" }, { "kind": "environment", "id": "e1", "name": "dev" }] });
        assert_eq!(servers(&hosts), [dev]);
    }

    #[test]
    fn a_text_never_sends_itself() {
        assert_eq!(payload("Un.\r\nDeux.", false), "\x1b[200~Un.\nDeux.\x1b[201~");
        // Nothing that was dictated can end the paste early, or press a key.
        assert_eq!(payload("a\x1b[201~\x03b", false), "a[201~b");
        assert_eq!(payload("--help", true), " --help");
    }

    #[test]
    fn explains_what_orca_refuses() {
        let refused = json!({ "ok": false, "error": { "message": "terminal_gone" } });
        assert_eq!(result(refused).unwrap_err().to_string(), "Orca : terminal_gone");
        assert_eq!(result(json!({ "ok": true, "result": 3 })).unwrap(), 3);
    }
}
