//! Where a dictation is about to land. A terminal is not like other apps: in a bare
//! shell, Enter runs whatever was written. With an agent inside, such as Claude
//! Code, it only sends a message.

use std::path::Path;

use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId};

use crate::context::{self, Embedded};
use crate::orca::{self, Agent};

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
    let (window, process) = front();
    match place(&processes(), process, &title(window)) {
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
    }
}

/// A terminal inside another app. Orca writes the title of the agent above it, VS Code
/// the name of the program. The title of the window says nothing: it may be a file's.
fn holds_an_agent(terminal: &Embedded, agents: &[Agent]) -> bool {
    let title = terminal.title.as_deref().unwrap_or_default();
    names_an_agent(&terminal.name) || names_an_agent(title) || agents.iter().any(|agent| agent.is_titled(title))
}

struct Process {
    id: u32,
    parent: u32,
    /// Lower case, without « .exe ».
    name: String,
}

fn place(all: &[Process], front: u32, title: &str) -> Place {
    let is_terminal = |p: &&Process| p.id == front && TERMINALS.contains(&p.name.as_str());
    if !all.iter().any(|p| is_terminal(&p)) {
        return Place::App;
    }
    if names_an_agent(title) {
        return Place::Agent;
    }
    // With several tabs, the window's title belongs to the one in sight. So what
    // runs below only tells when there is a single tab, hence a single shell.
    let children = |of: u32| all.iter().filter(move |p| p.parent == of && p.id != of);
    let tabs = children(front).filter(|p| p.name != "openconsole" && p.name != "conhost").count();
    let mut below: Vec<u32> = vec![front];
    let mut at = 0;
    while at < below.len() {
        let of = below[at];
        for child in children(of) {
            if tabs <= 1 && AGENTS.contains(&child.name.as_str()) {
                return Place::Agent;
            }
            if !below.contains(&child.id) {
                below.push(child.id);
            }
        }
        at += 1;
    }
    Place::Shell
}

/// Agents name the window they run in, even through SSH. Claude Code starts its
/// titles with a star, or with a turning sign while it works.
fn names_an_agent(title: &str) -> bool {
    let sign = |c: char| c == '✳' || ('\u{2801}'..='\u{28ff}').contains(&c);
    let words = title.to_lowercase();
    let mut words = words.split(|c: char| !c.is_alphanumeric());
    title.trim_start().starts_with(sign) || words.any(|word| AGENTS.contains(&word))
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
        assert!(names_an_agent("⠂ Corrige la pagination") && names_an_agent("kev@dev: claude"));
        assert!(!names_an_agent("kev@dev: ~/lab") && !names_an_agent("claudette.txt"));
    }

    #[test]
    fn the_screen_tells_when_nothing_else_does() {
        let rule = "─".repeat(60);
        assert!(shows_an_agent(&format!("● reçu\n\n{rule}\n❯ \n{rule}\n  Haiku 5.5\n\n\n")));
        assert!(shows_an_agent("› Explique ce dépôt\n\n  100% context left"));
        // A prompt of the same shape, and a frame that has scrolled up.
        assert!(!shows_an_agent("~/lab main\n❯ ls\nsrc  Cargo.toml\n~/lab main\n❯ "));
        let old = format!("{rule}\n❯ \n{rule}\n{}kev@dev:~$ ", "ligne\n".repeat(20));
        assert!(!shows_an_agent(&old) && !shows_an_agent(""));
    }

    #[test]
    fn this_program_is_in_the_list() {
        assert!(processes().iter().any(|p| p.id == std::process::id() && !p.name.is_empty()));
    }
}
