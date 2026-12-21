//! A trace of the crashes, in `crash.log` next to `config.toml`. A release build has no
//! console: without this file, a panic would leave nothing behind.
//!
//! The file stays on this PC. It holds the panic's message, which may quote what the
//! program was handling: so the diagnostic that is copied to send to someone only takes
//! the date and the place in the code (`last`), never the message.

use std::io::Write;
use std::path::{Path, PathBuf};

use windows::Win32::System::SystemInformation::GetLocalTime;

use crate::config;

/// The file is cut back to its latest half when it passes this.
const MOST: u64 = 256 * 1024;
const MARK: &str = "== ";

/// From now on, a panic on any thread is written down before the program stops.
pub fn watch() {
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let place = info.location().map(|at| format!("{}:{}", at.file(), at.line())).unwrap_or_default();
        let thread = std::thread::current().name().unwrap_or("?").to_string();
        let trace = std::backtrace::Backtrace::force_capture().to_string();
        let entry = entry(&now(), &thread, info.payload_as_str().unwrap_or("?"), &place, &trace);
        let _ = append(&file(), &entry);
        // In a terminal, the usual message too.
        before(info);
    }));
}

pub fn file() -> PathBuf {
    config::dir().join("crash.log")
}

/// When the last crash was, and where in the code. Not what it said.
pub fn last() -> Option<(String, String)> {
    last_in(&std::fs::read_to_string(file()).ok()?)
}

fn last_in(log: &str) -> Option<(String, String)> {
    let lines: Vec<&str> = log.lines().collect();
    let entry = &lines[lines.iter().rposition(|line| line.starts_with(MARK))?..];
    let when = entry[0].trim_start_matches(MARK).split("  ").next()?.to_string();
    let place = entry.iter().find_map(|line| line.strip_prefix("at "))?.to_string();
    Some((when, place))
}

fn entry(when: &str, thread: &str, message: &str, place: &str, trace: &str) -> String {
    format!(
        "{MARK}{when}  Notchvox {}  thread {thread}\n{message}\nat {place}\n{}\n\n",
        env!("CARGO_PKG_VERSION"),
        trace.trim_end()
    )
}

fn append(path: &Path, entry: &str) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    // Years of crashes must not fill the disk: the oldest half goes.
    if std::fs::metadata(path).is_ok_and(|file| file.len() > MOST) {
        let old = std::fs::read_to_string(path).unwrap_or_default();
        let half = old.len() / 2;
        let from = old[half..].find(MARK).map_or(old.len(), |at| half + at);
        std::fs::write(path, &old[from..])?;
    }
    std::fs::OpenOptions::new().create(true).append(true).open(path)?.write_all(entry.as_bytes())
}

/// « 2026-12-21 14:03:22 », local time.
fn now() -> String {
    // SAFETY: no precondition, returns a plain structure.
    let t = unsafe { GetLocalTime() };
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_crash_is_written_down_and_the_last_one_is_found() {
        let folder = std::env::temp_dir().join(format!("notchvox-crash-{}", std::process::id()));
        let file = folder.join("crash.log");
        append(&file, &entry("2026-12-20 09:00:00", "main", "first", "src/a.rs:1", "0: frame")).unwrap();
        append(&file, &entry("2026-12-21 14:03:22", "voice", "said « bonjour »", "src/voice.rs:42", "0: frame\n1: frame"))
            .unwrap();
        let log = std::fs::read_to_string(&file).unwrap();
        assert!(log.contains("first") && log.contains("thread voice") && log.contains("1: frame"));
        // What is copied to send to someone: when and where, not what was said.
        assert_eq!(last_in(&log), Some(("2026-12-21 14:03:22".into(), "src/voice.rs:42".into())));
        assert_eq!(last_in(""), None);
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn the_file_does_not_grow_for_ever() {
        let folder = std::env::temp_dir().join(format!("notchvox-crash-long-{}", std::process::id()));
        let file = folder.join("crash.log");
        let long = "x".repeat(40_000);
        for at in 0..12 {
            append(&file, &entry(&format!("2026-12-21 10:00:{at:02}"), "main", &long, "src/a.rs:1", "")).unwrap();
        }
        let log = std::fs::read_to_string(&file).unwrap();
        assert!((log.len() as u64) < MOST + 50_000);
        // Whole entries only, and the latest is there.
        assert!(log.starts_with(MARK));
        assert_eq!(last_in(&log).unwrap().0, "2026-12-21 10:00:11");
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
