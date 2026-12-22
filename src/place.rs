//! Where a dictation is about to land. A terminal is not like other apps: in a bare
//! shell, Enter runs whatever was written. With an agent inside, such as Claude
//! Code, it only sends a message.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::mem::ManuallyDrop;
use std::os::windows::io::FromRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::System::Console::{
    AttachConsole, FreeConsole, GetConsoleTitleW, GetStdHandle, STD_OUTPUT_HANDLE, SetStdHandle,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId};

use crate::context::{self, Embedded};
use crate::orca::{self, Agent};
use crate::win::Hwnd;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Place {
    /// Enter sends, or starts a new line.
    App,
    /// A terminal where an agent is at work.
    Agent,
    /// A terminal, and no sign of an agent: Enter could run a command.
    Shell,
}

const TERMINALS: [&str; 10] = [
    "alacritty",
    "cmd",
    "conhost",
    "mintty",
    "openconsole",
    "powershell",
    "pwsh",
    "wezterm-gui",
    "windowsterminal",
    "putty",
];
const AGENTS: [&str; 4] = ["claude", "codex", "grok", "opencode"];

/// Asks Orca about its agents while the user speaks, when that is where the text goes:
/// its answer takes a second.
pub fn prepare() {
    if orca_in_front() {
        orca::look();
    }
}

fn orca_in_front() -> bool {
    let (_, process) = front();
    processes().iter().any(|p| p.id == process && p.name == "orca")
}

fn front() -> (HWND, u32) {
    // SAFETY: both calls accept any window, even one that has just closed.
    unsafe {
        let window = GetForegroundWindow();
        let mut process = 0;
        GetWindowThreadProcessId(window, Some(&mut process));
        (window, process)
    }
}

/// The window in front, right now. With `sure`, takes a second more rather than
/// miss an agent of Orca that has just changed its title.
pub fn in_front(sure: bool) -> Place {
    destination(sure).0
}

/// The place in front, and the agent there when its name is known: « claude ».
pub fn destination(sure: bool) -> (Place, Option<&'static str>) {
    let (window, process) = front();
    let (place, name) = look(&processes(), process, &title(window), &console_titles);
    let found = match place {
        Place::App => match context::embedded_terminal() {
            Some(terminal) if holds_an_agent(&terminal, &orca::found()) => Place::Agent,
            Some(terminal) if sure && orca_in_front() => {
                orca::look();
                let terminal = context::embedded_terminal().unwrap_or(terminal);
                if holds_an_agent(&terminal, &orca::found()) { Place::Agent } else { Place::Shell }
            }
            Some(_) => Place::Shell,
            None => Place::App,
        },
        // Neither sees an agent in another tab, nor one at the other end of SSH.
        Place::Shell if context::screen().is_some_and(|screen| shows_an_agent(&screen)) => Place::Agent,
        place => place,
    };
    (found, name.filter(|_| found == Place::Agent))
}

/// A terminal inside another app. Orca writes the title of the agent above it, VS Code
/// the name of the program. The title of the window says nothing: it may be a file's.
fn holds_an_agent(terminal: &Embedded, agents: &[Agent]) -> bool {
    let title = terminal.title.as_deref().unwrap_or_default();
    names_an_agent(&terminal.name) || names_an_agent(title) || agents.iter().any(|agent| agent.is_titled(title))
}

/// Where an agent may be at work.
#[derive(Debug, Default, PartialEq)]
pub struct Folders {
    /// The one of the agent the user has in sight.
    pub sure: Option<PathBuf>,
    /// Every folder with an agent, the closest to that window first, to choose from.
    pub all: Vec<PathBuf>,
    /// The agent in sight, when its name is known: « Claude », « codex ».
    pub agent: Option<String>,
}

/// The folder of the agent in that window, or of `to`. Takes about a second with
/// Orca: not to be called from the UI thread.
pub fn folders(window: Option<Hwnd>, to: Option<&Agent>) -> Folders {
    let mut close = Vec::new();
    let mut sure = false;
    let mut name = to.map(|agent| agent.name.clone());
    let mut in_orca = orca::found();
    let all = processes();
    let sessions = sessions(&all);
    if let Some(agent) = to {
        close.extend(agent.folder());
        sure = true;
    } else if let Some(window) = window.map(Hwnd::hwnd) {
        let mut process = 0;
        // SAFETY: accepts any window, even one that has just closed.
        unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
        if all.iter().any(|p| p.id == process && p.name == "orca") {
            // First: the user may leave it while Orca answers.
            let terminal = context::embedded_terminal();
            in_orca = orca::here();
            let shown = terminal.and_then(|terminal| terminal.title).unwrap_or_default();
            let seen: Vec<&Agent> = in_orca.iter().filter(|agent| agent.is_titled(&shown)).collect();
            name = seen.first().map(|agent| agent.name.clone());
            close.extend(seen.into_iter().filter_map(Agent::folder));
            sure = true;
        } else {
            let title = title(window);
            name = look(&all, process, &title, &console_titles).1.map(String::from);
            let (tabs, seen) = tabs_of(&all, process, &title, &console_titles);
            close = below_of(&all, &tabs, &sessions);
            sure = seen;
        }
    }
    let running = in_orca.into_iter().filter_map(|agent| agent.folder());
    let others = sessions.into_iter().map(|(_, folder)| folder).chain(running);
    Folders { agent: name, ..settle(close, sure, others, &is_a_project) }
}

/// One folder in sight is the good one. With none, or several, the user chooses.
fn settle(
    close: Vec<PathBuf>,
    sure: bool,
    others: impl Iterator<Item = PathBuf>,
    is_a_project: &dyn Fn(&Path) -> bool,
) -> Folders {
    let mut all: Vec<PathBuf> = Vec::new();
    let mut add = |folders: &mut dyn Iterator<Item = PathBuf>| {
        for folder in folders {
            if !all.contains(&folder) && is_a_project(&folder) {
                all.push(folder);
            }
        }
        all.len()
    };
    let near = add(&mut close.into_iter());
    add(&mut { others });
    Folders { sure: all.first().filter(|_| sure && near == 1).cloned(), all, agent: None }
}

/// Not the whole personal folder, nor a drive: far too much to look through, and to show.
pub fn is_a_project(folder: &Path) -> bool {
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default();
    // Where the assistants answer questions: see `tools.rs`.
    let ours = folder.starts_with(std::env::temp_dir());
    folder.is_absolute() && folder.parent().is_some() && !home.starts_with(folder) && !ours && folder.is_dir()
}

/// The shell of the tab in sight, or the whole app when it is not a terminal. `false` when
/// it cannot tell which tab that is: these are all of them.
fn tabs_of(
    all: &[Process],
    front: u32,
    title: &str,
    titles: &dyn Fn(&[u32]) -> HashMap<u32, String>,
) -> (Vec<u32>, bool) {
    if !all.iter().any(|p| p.id == front && TERMINALS.contains(&p.name.as_str())) {
        return (vec![front], true);
    }
    let tabs: Vec<u32> = all
        .iter()
        .filter(|p| p.parent == front && p.id != front && p.name != "openconsole" && p.name != "conhost")
        .map(|p| p.id)
        .collect();
    if tabs.len() < 2 {
        // A shell in a window of its own has no tab: it is the one in front.
        return (if tabs.is_empty() { vec![front] } else { tabs }, true);
    }
    let shown = in_sight(&tabs, title, titles);
    if shown.is_empty() { (tabs, false) } else { (shown, true) }
}

/// The folders of the sessions that run from one of `tops`.
fn below_of(all: &[Process], tops: &[u32], sessions: &[(u32, PathBuf)]) -> Vec<PathBuf> {
    let mut below = tops.to_vec();
    let mut at = 0;
    while at < below.len() {
        let of = below[at];
        let children: Vec<u32> = all.iter().filter(|p| p.parent == of && !below.contains(&p.id)).map(|p| p.id).collect();
        below.extend(children);
        at += 1;
    }
    sessions.iter().filter(|(id, _)| below.contains(id)).map(|(_, folder)| folder.clone()).collect()
}

/// Where each Claude Code of this PC works, by its process. It writes that itself, in a
/// file per session. Not documented: without them, the user chooses the folder.
fn sessions(all: &[Process]) -> Vec<(u32, PathBuf)> {
    let settings = std::env::var_os("CLAUDE_CONFIG_DIR").filter(|folder| !folder.is_empty()).map(PathBuf::from);
    let home = || PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join(".claude");
    let Ok(files) = std::fs::read_dir(settings.unwrap_or_else(home).join("sessions")) else { return vec![] };
    files
        .flatten()
        .filter(|file| file.path().extension().is_some_and(|kind| kind == "json"))
        .filter_map(|file| session(&std::fs::read_to_string(file.path()).ok()?))
        // One that stopped at once leaves its file, and Windows gives its number to another.
        .filter(|(id, _)| all.iter().any(|p| p.id == *id && ["claude", "node", "bun"].contains(&p.name.as_str())))
        .collect()
}

fn session(file: &str) -> Option<(u32, PathBuf)> {
    let session: serde_json::Value = serde_json::from_str(file).ok()?;
    Some((session["pid"].as_u64()?.try_into().ok()?, session["cwd"].as_str()?.into()))
}

struct Process {
    id: u32,
    parent: u32,
    /// Lower case, without « .exe ».
    name: String,
}

#[cfg(test)]
fn place(all: &[Process], front: u32, title: &str) -> Place {
    look(all, front, title, &|_| HashMap::new()).0
}

/// The terminal in front, from its processes and its title. `titles` gives the title of
/// the console each process is in.
fn look(
    all: &[Process],
    front: u32,
    title: &str,
    titles: &dyn Fn(&[u32]) -> HashMap<u32, String>,
) -> (Place, Option<&'static str>) {
    let is_terminal = |p: &&Process| p.id == front && TERMINALS.contains(&p.name.as_str());
    if !all.iter().any(|p| is_terminal(&p)) {
        return (Place::App, None);
    }
    if let Some(name) = agent_named(title) {
        return (Place::Agent, Some(name));
    }
    let children = |of: u32| all.iter().filter(move |p| p.parent == of && p.id != of);
    // One shell per tab, right below the terminal, each with its own console.
    let tabs: Vec<(u32, Option<&'static str>)> = children(front)
        .filter(|p| p.name != "openconsole" && p.name != "conhost")
        .map(|tab| (tab.id, agent_below(all, tab)))
        .collect();
    match tabs.as_slice() {
        [] => (Place::Shell, None),
        [(_, agent)] => (if agent.is_some() { Place::Agent } else { Place::Shell }, *agent),
        // The window's title is the one of the tab in sight, and each tab's console has
        // that title: so the tab in sight is the one whose console has the window's title.
        _ if tabs.iter().all(|(_, agent)| agent.is_none()) => (Place::Shell, None),
        _ => {
            let ids: Vec<u32> = tabs.iter().map(|(id, _)| *id).collect();
            let shown = in_sight(&ids, title, titles);
            let in_sight: Vec<_> = tabs.iter().filter(|(id, _)| shown.contains(id)).collect();
            // Two tabs of the same title, one of them a shell: Enter must not run a command.
            match in_sight.as_slice() {
                [first, ..] if in_sight.iter().all(|(_, agent)| agent.is_some()) => (Place::Agent, first.1),
                _ => (Place::Shell, None),
            }
        }
    }
}

/// The tabs whose console has the title of the window. Several may have the same.
fn in_sight(tabs: &[u32], title: &str, titles: &dyn Fn(&[u32]) -> HashMap<u32, String>) -> Vec<u32> {
    let consoles = titles(tabs);
    // The sign turns while Claude Code works: it may have moved between the two readings.
    let bare = |title: &str| title.trim().trim_start_matches(is_sign).trim().to_string();
    let shown = bare(title);
    let has_it = |its: &String| !bare(its).is_empty() && shown.ends_with(&bare(its));
    tabs.iter().copied().filter(|id| consoles.get(id).is_some_and(has_it)).collect()
}

/// The first agent among what runs from `tab`.
fn agent_below(all: &[Process], tab: &Process) -> Option<&'static str> {
    let mut below = vec![tab.id];
    let mut at = 0;
    while at < below.len() {
        let of = below[at];
        for child in all.iter().filter(|p| p.parent == of && p.id != of) {
            if let Some(name) = AGENTS.iter().find(|name| **name == child.name) {
                return Some(name);
            }
            if !below.contains(&child.id) {
                below.push(child.id);
            }
        }
        at += 1;
    }
    AGENTS.iter().find(|name| **name == tab.name).copied()
}

/// Asked of Notchvox itself, in a process of its own: to read a console, a program must
/// leave its own and join that one, and Notchvox keeps its console in `make dev`.
pub const CONSOLE_TITLES: &str = "--console-titles";

/// The title of the console each process is in. Empty when it cannot tell, in time.
fn console_titles(processes: &[u32]) -> HashMap<u32, String> {
    std::env::current_exe().map(|me| titles_from(&me, processes)).unwrap_or_default()
}

fn titles_from(program: &Path, processes: &[u32]) -> HashMap<u32, String> {
    let ask = || -> Option<HashMap<u32, String>> {
        let mut command = Command::new(program);
        command.arg(CONSOLE_TITLES).args(processes.iter().map(u32::to_string));
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .ok()?;
        let end = Instant::now() + Duration::from_secs(2);
        while child.try_wait().ok()?.is_none() {
            if Instant::now() > end {
                let _ = child.kill();
                return None;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let mut text = String::new();
        child.stdout.take()?.read_to_string(&mut text).ok()?;
        Some(parse_titles(&text))
    };
    ask().unwrap_or_default()
}

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn parse_titles(text: &str) -> HashMap<u32, String> {
    text.lines()
        .filter_map(|line| {
            let (id, title) = line.split_once('\t')?;
            Some((id.parse().ok()?, title.to_string()))
        })
        .collect()
}

/// The other end of `console_titles`: one line per process, its number and its title.
pub fn print_console_titles(processes: &[String]) {
    // SAFETY: the handle is the one we were started with; consoles are joined and left
    // one at a time, and the handle is given back before writing to it.
    unsafe {
        let Ok(out) = GetStdHandle(STD_OUTPUT_HANDLE) else { return };
        let mut lines = String::new();
        for id in processes.iter().filter_map(|id| id.parse::<u32>().ok()) {
            let _ = FreeConsole();
            if AttachConsole(id).is_err() {
                continue;
            }
            let mut title = [0u16; 1024];
            let length = GetConsoleTitleW(&mut title) as usize;
            let _ = FreeConsole();
            let title = String::from_utf16_lossy(&title[..length.min(title.len())]);
            lines += &format!("{id}\t{}\n", title.replace(['\t', '\n', '\r'], " "));
        }
        let _ = SetStdHandle(STD_OUTPUT_HANDLE, out);
        let mut file = ManuallyDrop::new(std::fs::File::from_raw_handle(out.0));
        let _ = file.write_all(lines.as_bytes());
    }
}

fn is_sign(c: char) -> bool {
    c == '✳' || ('\u{2801}'..='\u{28ff}').contains(&c)
}

/// Agents name the window they run in, even through SSH. Claude Code starts its
/// titles with a star, or with a turning sign while it works.
fn names_an_agent(title: &str) -> bool {
    agent_named(title).is_some()
}

fn agent_named(title: &str) -> Option<&'static str> {
    if title.trim_start().starts_with(is_sign) {
        return Some("claude");
    }
    let words = title.to_lowercase();
    let mut words = words.split(|c: char| !c.is_alphanumeric());
    words.find_map(|word| AGENTS.iter().find(|name| **name == word).copied())
}

/// Claude Code draws its field between two long lines, at the bottom. Codex and
/// others write their shortcuts there.
fn shows_an_agent(screen: &str) -> bool {
    let lines: Vec<&str> = screen.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
    let bottom = &lines[lines.len().saturating_sub(12)..];
    let is_rule = |line: &&str| line.chars().filter(|c| matches!(c, '─' | '━')).count() >= 20;
    let field = bottom
        .iter()
        .position(is_rule)
        .is_some_and(|at| bottom[at + 1..].iter().any(|line| line.starts_with(['❯', '›', '>'])));
    let hints = ["shift+tab to cycle", "? for shortcuts", "context left", "esc to interrupt"];
    field || bottom.iter().any(|line| hints.iter().any(|hint| line.contains(hint)))
}

fn title(window: HWND) -> String {
    let mut text = [0u16; 256];
    // SAFETY: the buffer outlives the call, which knows its length.
    let length = unsafe { GetWindowTextW(window, &mut text) };
    String::from_utf16_lossy(&text[..length.max(0) as usize])
}

fn processes() -> Vec<Process> {
    let mut all = Vec::new();
    // SAFETY: `entry` says its size, as asked, and the snapshot is closed once.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return all };
        let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        while more {
            let end = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(entry.szExeFile.len());
            let file = String::from_utf16_lossy(&entry.szExeFile[..end]).to_lowercase();
            let name = Path::new(&file).file_stem().map_or(file.clone(), |stem| stem.to_string_lossy().into_owned());
            all.push(Process { id: entry.th32ProcessID, parent: entry.th32ParentProcessID, name });
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(list: &[(u32, u32, &str)]) -> Vec<Process> {
        list.iter().map(|(id, parent, name)| Process { id: *id, parent: *parent, name: (*name).into() }).collect()
    }

    #[test]
    fn tells_a_shell_from_an_agent() {
        let shell = [(1, 0, "windowsterminal"), (2, 1, "openconsole"), (3, 1, "powershell"), (9, 0, "orca")];
        assert_eq!(place(&all(&shell), 1, "Windows PowerShell"), Place::Shell);
        assert_eq!(place(&all(&shell), 9, "Orca"), Place::App);

        let agent = [&shell[..], &[(4, 3, "claude")]].concat();
        assert_eq!(place(&all(&agent), 1, "Windows PowerShell"), Place::Agent);
        // Started from another place: not the one in front.
        let elsewhere = [&shell[..], &[(4, 9, "claude")]].concat();
        assert_eq!(place(&all(&elsewhere), 1, "Windows PowerShell"), Place::Shell);
        // Two tabs: the agent may be in the one that is not in sight.
        let tabs = [&agent[..], &[(5, 1, "cmd")]].concat();
        assert_eq!(place(&all(&tabs), 1, "cmd"), Place::Shell);
        assert_eq!(place(&all(&tabs), 1, "✳ Corrige la pagination"), Place::Agent);
    }

    #[test]
    fn finds_the_folder_of_the_agent_in_sight() {
        // Two tabs with Claude Code, one with a shell, and another agent elsewhere.
        let wt = all(&[
            (1, 0, "windowsterminal"),
            (2, 1, "openconsole"),
            (3, 1, "pwsh"),
            (4, 3, "claude"),
            (5, 1, "pwsh"),
            (6, 5, "node"),
            (7, 1, "cmd"),
            (8, 0, "code"),
            (9, 8, "claude"),
        ]);
        let sessions = [(4, "site"), (6, "api"), (9, "docs")].map(|(id, folder)| (id, PathBuf::from(folder)));
        let titles = |_: &[u32]| {
            [(3, "✳ Page d'accueil"), (5, "⠐ Pagination"), (7, "cmd")].map(|(id, t)| (id, t.to_string())).into()
        };
        let look = |front: u32, title: &str| {
            let (tabs, sure) = tabs_of(&wt, front, title, &titles);
            let others = sessions.iter().map(|(_, folder)| folder.clone());
            settle(below_of(&wt, &tabs, &sessions), sure, others, &|folder| folder != Path::new("docs") || front == 8)
        };
        let sure = |folders: &Folders| folders.sure.as_ref().map(|folder| folder.display().to_string());
        assert_eq!(sure(&look(1, "✳ Page d'accueil")).as_deref(), Some("site"));
        // Its sign turned meanwhile.
        assert_eq!(sure(&look(1, "⠂ Pagination")).as_deref(), Some("api"));
        // A shell in sight, or a tab it cannot tell: the user chooses, among the projects.
        let shell = look(1, "cmd");
        assert_eq!((sure(&shell), shell.all), (None, vec!["site".into(), "api".into()]));
        assert_eq!(sure(&look(1, "?")), None);
        assert_eq!(sure(&look(8, "main.rs")).as_deref(), Some("docs"));
    }

    /// `cargo test real_folders -- --ignored --nocapture`, from a Claude Code session.
    #[test]
    #[ignore = "needs Claude Code at work in this folder"]
    fn real_folders() {
        let start = Instant::now();
        let found = folders(Hwnd::of_another_app(), None);
        println!("{found:?} in {:?}", start.elapsed());
        assert!(found.all.contains(&PathBuf::from(env!("CARGO_MANIFEST_DIR"))));
    }

    #[test]
    fn a_whole_disk_is_not_a_project() {
        let home = PathBuf::from(std::env::var_os("USERPROFILE").unwrap());
        assert!(!is_a_project(&home) && !is_a_project(home.parent().unwrap()) && !is_a_project(Path::new(r"C:\")));
        assert!(!is_a_project(&std::env::temp_dir()) && !is_a_project(Path::new("src")));
        assert!(is_a_project(Path::new(env!("CARGO_MANIFEST_DIR"))));
        assert_eq!(session(r#"{"pid":7,"cwd":"C:\\a","kind":"interactive"}"#), Some((7, r"C:\a".into())));
        assert_eq!(session(r#"{"cwd":"C:\\a"}"#), None);
    }

    #[test]
    fn the_tab_in_sight_is_the_one_whose_console_has_the_window_title() {
        // Windows Terminal, a cmd tab and a PowerShell tab where Claude Code runs.
        let wt = all(&[
            (1, 0, "windowsterminal"),
            (2, 1, "openconsole"),
            (3, 1, "cmd"),
            (4, 1, "openconsole"),
            (5, 1, "pwsh"),
            (6, 5, "node"),
            (7, 6, "claude"),
        ]);
        let titles = |tabs: &[u32]| -> HashMap<u32, String> {
            tabs.iter().map(|id| (*id, if *id == 3 { "Shell un" } else { "Agent deux" }.to_string())).collect()
        };
        assert_eq!(look(&wt, 1, "Agent deux", &titles), (Place::Agent, Some("claude")));
        assert_eq!(look(&wt, 1, "Shell un", &titles), (Place::Shell, None));
        // Run as administrator, the window's title has more in front.
        assert_eq!(look(&wt, 1, "Administrateur : Agent deux", &titles).0, Place::Agent);
        // Two tabs of the same title, or titles that could not be read: no Enter.
        let same = |tabs: &[u32]| -> HashMap<u32, String> { tabs.iter().map(|id| (*id, "pwsh".into())).collect() };
        assert_eq!(look(&wt, 1, "pwsh", &same).0, Place::Shell);
        assert_eq!(look(&wt, 1, "Agent deux", &|_| HashMap::new()).0, Place::Shell);
        // No agent in any tab: nothing to ask.
        let shells = all(&[(1, 0, "windowsterminal"), (3, 1, "cmd"), (5, 1, "pwsh")]);
        let never = |_: &[u32]| -> HashMap<u32, String> { panic!("no need to read the consoles") };
        assert_eq!(look(&shells, 1, "pwsh", &never).0, Place::Shell);
    }

    /// Needs a Windows Terminal open with a shell tab and a Claude Code tab, and Notchvox
    /// built: `NOTCHVOX_EXE=target\debug\notchvox.exe cargo test -- --ignored real_windows_terminal`.
    /// It names the window's title and what it found, for the tab in sight.
    #[test]
    #[ignore]
    fn real_windows_terminal() {
        use windows::Win32::UI::WindowsAndMessaging::FindWindowW;
        use windows::core::w;
        let program = std::path::PathBuf::from(std::env::var("NOTCHVOX_EXE").expect("NOTCHVOX_EXE"));
        // SAFETY: a plain lookup by class name.
        let window = unsafe { FindWindowW(w!("CASCADIA_HOSTING_WINDOW_CLASS"), None) }.expect("Windows Terminal");
        let mut process = 0;
        // SAFETY: any window is accepted.
        unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
        let shown = title(window);
        let found = look(&processes(), process, &shown, &|tabs| titles_from(&program, tabs));
        println!("RESULT {shown:?} -> {found:?}");
        if let Ok(expected) = std::env::var("NOTCHVOX_EXPECT") {
            assert_eq!(format!("{:?}", found.0), expected);
        }
    }

    #[test]
    fn console_titles_come_back_one_per_line() {
        let titles = parse_titles("25448\tShell un\n22512\t✳ Agent deux\nbruit\n");
        assert_eq!((titles[&25448].as_str(), titles[&22512].as_str(), titles.len()), ("Shell un", "✳ Agent deux", 2));
    }

    #[test]
    fn the_title_names_the_agent() {
        assert_eq!(agent_named("✳ Corrige la pagination"), Some("claude"));
        assert_eq!(agent_named("ada@dev: codex"), Some("codex"));
        assert_eq!(agent_named("Windows PowerShell"), None);
    }

    #[test]
    fn a_terminal_inside_orca_or_vs_code() {
        let terminal = |name: &str, title: Option<&str>| Embedded { name: name.into(), title: title.map(String::from) };
        let agents = [Agent::called("Corrige la pagination"), Agent::called("")];
        let orca = |title| holds_an_agent(&terminal("Saisie du terminal", title), &agents);
        assert!(orca(Some("Modifier le titre du volet : Corrige la pagination")));
        assert!(orca(Some("Modifier le titre du volet : Claude Code")));
        // An agent without a title must not make one of every terminal.
        assert!(!orca(Some("Modifier le titre du volet : Terminal 1")) && !orca(None));

        assert!(holds_an_agent(&terminal("Terminal 2, claude", None), &[]));
        assert!(!holds_an_agent(&terminal("Terminal 1, powershell", None), &[]));
    }

    #[test]
    fn the_title_tells_through_ssh() {
        assert!(names_an_agent("⠂ Corrige la pagination") && names_an_agent("ada@dev: claude"));
        assert!(!names_an_agent("ada@dev: ~/lab") && !names_an_agent("claudette.txt"));
    }

    #[test]
    fn the_screen_tells_when_nothing_else_does() {
        let rule = "─".repeat(60);
        assert!(shows_an_agent(&format!("● reçu\n\n{rule}\n❯ \n{rule}\n  Haiku 5.5\n\n\n")));
        assert!(shows_an_agent("› Explique ce dépôt\n\n  100% context left"));
        // A prompt of the same shape, and a frame that has scrolled up.
        assert!(!shows_an_agent("~/lab main\n❯ ls\nsrc  Cargo.toml\n~/lab main\n❯ "));
        let old = format!("{rule}\n❯ \n{rule}\n{}ada@dev:~$ ", "ligne\n".repeat(20));
        assert!(!shows_an_agent(&old) && !shows_an_agent(""));
    }

    #[test]
    fn this_program_is_in_the_list() {
        assert!(processes().iter().any(|p| p.id == std::process::id() && !p.name.is_empty()));
    }
}
