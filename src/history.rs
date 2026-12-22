//! The conversations with the assistants, in an SQLite file next to `config.toml`.
//! They never leave this PC, apart from the few exchanges told again to the
//! assistant that goes on with one. Dictations are not kept.
//!
//! Also what is being asked right now: the bar and the window show the same thing.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension as _, Transaction, params};
use windows::Win32::System::SystemInformation::GetLocalTime;

use crate::agent::{Conversation, Failure, Reply};
use crate::config::Config;
use crate::{config, journal, t};

#[derive(Clone, Debug, PartialEq)]
pub struct Exchange {
    pub question: String,
    pub reply: Reply,
    /// The model that answered.
    pub by: String,
    /// What the question sounded like, 0 to 100. Empty when it was typed.
    pub voice: Vec<u8>,
}

/// A question without its answer, yet or at all.
#[derive(Clone)]
pub struct Asked {
    pub question: String,
    pub voice: Vec<u8>,
    pub since: Instant,
}

/// Everything to show about a conversation.
#[derive(Clone, Default)]
pub struct View {
    pub exchanges: Vec<Exchange>,
    pub pending: Option<Asked>,
    pub failed: Option<(Asked, Failure)>,
    pub note: Option<&'static str>,
}

impl View {
    pub fn is_empty(&self) -> bool {
        self.exchanges.is_empty() && self.pending.is_none() && self.failed.is_none()
    }
}

/// A line of the list.
#[derive(Clone, Debug, PartialEq)]
pub struct Title {
    pub id: String,
    /// What was asked first.
    pub text: String,
    /// The local day of the last exchange, counted from 1970.
    pub day: i64,
}

/// Raise it with every change of the tables, and say how to get there in `open`.
const VERSION: i64 = 1;
const TABLES: &str = "
    CREATE TABLE talks (
        id TEXT PRIMARY KEY,
        day INTEGER NOT NULL,
        at INTEGER NOT NULL
    ) STRICT;
    CREATE TABLE exchanges (
        id INTEGER PRIMARY KEY,
        talk TEXT NOT NULL REFERENCES talks (id) ON DELETE CASCADE,
        question TEXT NOT NULL,
        answer TEXT NOT NULL,
        sources TEXT NOT NULL,
        model TEXT NOT NULL,
        voice BLOB NOT NULL
    ) STRICT;
    CREATE INDEX exchanges_of_a_talk ON exchanges (talk, id);
    PRAGMA user_version = 1;
";

struct Memory {
    /// `None` when the file cannot be used, or in a demo.
    disk: Option<Connection>,
    /// The conversations that are not to be kept. Same tables.
    passing: Connection,
    /// The assistants' own sessions: cheaper than telling them the start again.
    live: HashMap<String, Conversation>,
    /// With a number: an answer that comes after the user gave up is dropped.
    pending: HashMap<String, (u64, Asked)>,
    failed: HashMap<String, (Asked, Failure)>,
    /// What the last answer could not do as asked.
    notes: HashMap<String, &'static str>,
    asked: u64,
}

static MEMORY: Mutex<Option<Memory>> = Mutex::new(None);

fn lock() -> MutexGuard<'static, Option<Memory>> {
    MEMORY.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn with<T>(act: impl FnOnce(&mut Memory) -> T) -> T {
    let mut memory = lock();
    act(memory.get_or_insert_with(|| {
        let file = config::dir().join("conversations.db");
        let open = std::fs::create_dir_all(config::dir()).map_err(anyhow::Error::from).and_then(|()| on_disk(&file));
        let disk = open.map_err(|err| journal::note(t!("journal.talks_unreadable", error = format_args!("{err:#}"))));
        Memory::new(disk.ok())
    }))
}

/// Nothing is read nor written from now on: for a screenshot, and for tests.
pub fn stay_in_memory() {
    let mut memory = lock();
    if memory.is_none() {
        *memory = Some(Memory::new(None));
    }
}

fn on_disk(file: &Path) -> anyhow::Result<Connection> {
    open(Connection::open(file)?)
}

fn open(mut connection: Connection) -> anyhow::Result<Connection> {
    // What is erased must not stay readable in the file.
    connection.execute_batch("PRAGMA foreign_keys = ON; PRAGMA secure_delete = ON;")?;
    let change = connection.transaction()?;
    match change.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0))? {
        0 => change.execute_batch(TABLES)?,
        VERSION => {}
        // Made by a later Notchvox: writing in it could break it.
        _ => anyhow::bail!(t!("talk.too_recent")),
    }
    change.commit()?;
    Ok(connection)
}

impl Memory {
    fn new(disk: Option<Connection>) -> Self {
        let passing = Connection::open_in_memory().map_err(anyhow::Error::from).and_then(open);
        Self {
            disk,
            // Needs neither a file nor a network: only a lack of memory stops it.
            passing: passing.expect("an SQLite base in memory"),
            live: HashMap::new(),
            pending: HashMap::new(),
            failed: HashMap::new(),
            notes: HashMap::new(),
            asked: 0,
        }
    }

    fn bases(&self) -> impl Iterator<Item = &Connection> {
        self.disk.iter().chain([&self.passing])
    }

    /// Where a conversation goes on. A new one is kept if the user wants it.
    fn base(&mut self, id: &str, keep: bool) -> &mut Connection {
        let kept = self.disk.as_ref().is_some_and(|disk| has(disk, id));
        let passing = has(&self.passing, id);
        match &mut self.disk {
            Some(disk) if kept || (keep && !passing) => disk,
            _ => &mut self.passing,
        }
    }

    fn exchanges(&self, id: &str) -> Vec<Exchange> {
        let read = |base| exchanges(base, id).map_err(note).unwrap_or_default();
        self.bases().map(read).find(|found| !found.is_empty()).unwrap_or_default()
    }

    fn add(&mut self, id: &str, exchange: &Exchange, keep: bool) {
        let add = |base: &mut Connection| -> rusqlite::Result<()> {
            let change = base.transaction()?;
            write(&change, id, exchange)?;
            change.commit()
        };
        if let Err(err) = add(self.base(id, keep)) {
            journal::note(t!("journal.talk_not_kept", error = err));
        }
    }
}

fn note(err: rusqlite::Error) {
    journal::note(t!("journal.talks_unreadable", error = err));
}

fn has(base: &Connection, id: &str) -> bool {
    let found = base.query_row("SELECT 1 FROM talks WHERE id = ?1", [id], |_| Ok(())).optional();
    matches!(found, Ok(Some(())))
}

fn write(change: &Transaction, id: &str, exchange: &Exchange) -> rusqlite::Result<()> {
    change.execute(
        "INSERT INTO talks (id, day, at) VALUES (?1, ?2, ?3)
         ON CONFLICT (id) DO UPDATE SET day = excluded.day, at = excluded.at",
        params![id, today(), now() as i64],
    )?;
    let sources = serde_json::to_string(&exchange.reply.sources).unwrap_or_else(|_| "[]".into());
    change.execute(
        "INSERT INTO exchanges (talk, question, answer, sources, model, voice) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![id, exchange.question, exchange.reply.text, sources, exchange.by, exchange.voice],
    )?;
    Ok(())
}

fn exchanges(base: &Connection, id: &str) -> rusqlite::Result<Vec<Exchange>> {
    let mut query = base
        .prepare_cached("SELECT question, answer, sources, model, voice FROM exchanges WHERE talk = ?1 ORDER BY id")?;
    let rows = query.query_map([id], |row| {
        let sources = serde_json::from_str(&row.get::<_, String>(2)?).unwrap_or_default();
        Ok(Exchange {
            question: row.get(0)?,
            reply: Reply { text: row.get(1)?, sources },
            by: row.get(3)?,
            voice: row.get(4)?,
        })
    })?;
    rows.collect()
}

/// With the time of the last exchange, to sort them.
fn titles_of(base: &Connection) -> rusqlite::Result<Vec<(i64, Title)>> {
    let mut query = base.prepare_cached(
        "SELECT talks.id, talks.day, talks.at, exchanges.question FROM talks
         JOIN exchanges ON exchanges.id = (SELECT min(id) FROM exchanges WHERE talk = talks.id)",
    )?;
    let rows = query.query_map([], |row| {
        let text = one_line(&row.get::<_, String>(3)?);
        Ok((row.get(2)?, Title { id: row.get(0)?, text, day: row.get(1)? }))
    })?;
    rows.collect()
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn now() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos()
}

/// For a new conversation. It exists once something was asked.
pub fn new_id() -> String {
    now().to_string()
}

/// A question has no answer yet, in any conversation.
pub fn is_waiting() -> bool {
    with(|memory| !memory.pending.is_empty())
}

/// The latest first.
pub fn titles() -> Vec<Title> {
    with(|memory| {
        let mut all: Vec<(i64, Title)> =
            memory.bases().flat_map(|base| titles_of(base).map_err(note).unwrap_or_default()).collect();
        // Their first question has no answer yet.
        let waiting = memory.pending.iter().map(|(id, (_, asked))| (id, asked));
        let first = waiting.chain(memory.failed.iter().map(|(id, (asked, _))| (id, asked)));
        let mut new: Vec<(i64, Title)> = Vec::new();
        for (id, asked) in first {
            if !all.iter().any(|(_, title)| title.id == *id) {
                new.push((now() as i64, Title { id: id.clone(), text: one_line(&asked.question), day: today() }));
            }
        }
        all.extend(new);
        all.sort_by(|(a, x), (b, y)| b.cmp(a).then_with(|| y.id.cmp(&x.id)));
        all.into_iter().map(|(_, title)| title).collect()
    })
}

/// The conversations where these words were said, by either side.
pub fn matching(words: &str) -> Vec<String> {
    // « % » and « _ » mean something to SQL.
    let words = words.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_");
    let pattern = format!("%{words}%");
    let find = |base: &Connection| -> rusqlite::Result<Vec<String>> {
        let mut query = base.prepare_cached(
            "SELECT DISTINCT talk FROM exchanges WHERE question LIKE ?1 ESCAPE '\\' OR answer LIKE ?1 ESCAPE '\\'",
        )?;
        query.query_map([&pattern], |row| row.get(0))?.collect()
    };
    with(|memory| memory.bases().flat_map(|base| find(base).map_err(note).unwrap_or_default()).collect())
}

pub fn view(id: &str) -> View {
    with(|memory| View {
        exchanges: memory.exchanges(id),
        pending: memory.pending.get(id).map(|(_, asked)| asked.clone()),
        failed: memory.failed.get(id).cloned(),
        note: memory.notes.get(id).copied(),
    })
}

/// The user asks: `answer` does the rest, away from the windows. `None` while the
/// last question still waits.
pub fn ask(id: &str, question: &str, voice: Vec<u8>) -> Option<u64> {
    with(|memory| {
        if memory.pending.contains_key(id) {
            return None;
        }
        memory.failed.remove(id);
        memory.notes.remove(id);
        memory.asked += 1;
        let asked = Asked { question: question.to_string(), voice, since: Instant::now() };
        memory.pending.insert(id.to_string(), (memory.asked, asked));
        Some(memory.asked)
    })
}

/// Blocking: run it off the UI thread.
pub fn answer(id: &str, number: u64, config: &Config) {
    let Some((asked, mut conversation)) = with(|memory| {
        let (_, asked) = memory.pending.get(id).filter(|(known, _)| *known == number)?;
        Some((asked.clone(), memory.conversation(id)))
    }) else {
        return;
    };
    let reply = conversation.ask(&asked.question, config);
    with(|memory| {
        if memory.pending.get(id).is_none_or(|(known, _)| *known != number) {
            return;
        }
        memory.pending.remove(id);
        match reply {
            Ok(reply) => {
                let by = conversation.by().to_string();
                let exchange = Exchange { question: asked.question, reply, by, voice: asked.voice };
                memory.add(id, &exchange, config.keep_conversations);
                memory.notes.extend(conversation.note().map(|note| (id.to_string(), note)));
                memory.live.insert(id.to_string(), conversation);
            }
            Err(err) => _ = memory.failed.insert(id.to_string(), (asked, err.into())),
        }
    });
}

impl Memory {
    /// To go on with it, with any assistant.
    fn conversation(&self, id: &str) -> Conversation {
        self.live.get(id).cloned().unwrap_or_else(|| {
            Conversation::of(self.exchanges(id).into_iter().map(|e| (e.question, e.reply.text)).collect())
        })
    }
}

/// An exchange that took place in the bar.
pub fn add(id: &str, exchange: &Exchange, conversation: Conversation, keep: bool) {
    with(|memory| {
        memory.add(id, exchange, keep);
        memory.live.insert(id.to_string(), conversation);
    });
}

/// Gives the question back, to correct it. Its answer will not be shown.
pub fn give_up(id: &str) -> Option<Asked> {
    with(|memory| memory.pending.remove(id).map(|(_, asked)| asked))
}

/// Takes the question that failed, to ask it again.
pub fn take_failed(id: &str) -> Option<Asked> {
    with(|memory| memory.failed.remove(id).map(|(asked, _)| asked))
}

pub fn erase(id: &str) -> anyhow::Result<()> {
    with(|memory| {
        memory.forget(|known| known == id);
        for base in memory.bases() {
            base.execute("DELETE FROM talks WHERE id = ?1", [id])?;
        }
        Ok(())
    })
}

pub fn erase_all() -> anyhow::Result<()> {
    with(|memory| {
        memory.forget(|_| true);
        for base in memory.bases() {
            base.execute("DELETE FROM talks", [])?;
            // Gives the room back to the disk too.
            base.execute_batch("VACUUM")?;
        }
        Ok(())
    })
}

impl Memory {
    fn forget(&mut self, gone: impl Fn(&str) -> bool) {
        self.live.retain(|id, _| !gone(id));
        self.pending.retain(|id, _| !gone(id));
        self.failed.retain(|id, _| !gone(id));
    }
}

/// For a screenshot: a conversation of some days ago, or a question that failed.
pub fn pretend(id: &str, days_ago: i64) {
    with(|memory| {
        let values = params![id, today() - days_ago, now() as i64 - days_ago * 86_400_000_000_000];
        let _ = memory.passing.execute("UPDATE talks SET day = ?2, at = ?3 WHERE id = ?1", values);
    });
}

pub fn pretend_failure(id: &str, question: &str) {
    let failure = Failure {
        title: t!("assistant.sign_in_title"),
        text: t!("assistant.signed_out", name = "Claude Code"),
        command: Some("claude auth login"),
    };
    let asked = Asked { question: question.into(), voice: vec![], since: Instant::now() };
    with(|memory| memory.failed.insert(id.into(), (asked, failure)));
}

/// What a sentence looked like: a few bars, the loudest moment of each part.
pub fn trace(levels: &[f32]) -> Vec<u8> {
    let count = (levels.len() / 10).clamp(6, 15);
    let part = levels.len().div_ceil(count).max(1);
    let loudest = |part: &[f32]| part.iter().fold(0.0f32, |loudest, level| loudest.max(*level));
    levels.chunks(part).map(|part| (loudest(part).clamp(0.0, 1.0) * 100.0).round() as u8).collect()
}

/// The local day, counted from 1970 (Howard Hinnant's algorithm).
pub fn today() -> i64 {
    // SAFETY: no precondition, returns a plain structure.
    let t = unsafe { GetLocalTime() };
    days(i64::from(t.wYear), i64::from(t.wMonth), i64::from(t.wDay))
}

fn days(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year - era * 400;
    let of_year = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::Source;

    fn exchange(question: &str) -> Exchange {
        let sources = vec![Source { title: "Git".into(), url: "https://git-scm.com/docs".into() }];
        Exchange {
            question: question.into(),
            reply: Reply { text: "Réponse".into(), sources },
            by: "Claude Opus 5.5".into(),
            voice: vec![0, 40, 100],
        }
    }

    #[test]
    fn a_file_comes_back_as_it_was_left() {
        let folder = std::env::temp_dir().join(format!("notchvox-talks-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let file = folder.join("conversations.db");
        let mut memory = Memory::new(Some(on_disk(&file).unwrap()));
        memory.add("a", &exchange("  Quel\ntemps ?"), true);
        memory.add("a", &exchange("Et demain ?"), true);
        memory.add("secret", &exchange("Un cadeau pour Chloé"), false);
        // A conversation stays where it began, whatever the setting says later.
        memory.add("secret", &exchange("Pas trop cher"), true);
        drop(memory);

        let memory = Memory::new(Some(on_disk(&file).unwrap()));
        assert_eq!(memory.exchanges("a"), [exchange("  Quel\ntemps ?"), exchange("Et demain ?")]);
        assert!(memory.exchanges("secret").is_empty());
        let titles = titles_of(memory.disk.as_ref().unwrap()).unwrap();
        assert_eq!(titles.len(), 1);
        assert_eq!((titles[0].1.text.as_str(), titles[0].1.day), ("Quel temps ?", today()));

        // Erased: its exchanges go with it, and no trace stays in the file.
        let disk = memory.disk.as_ref().unwrap();
        disk.execute("DELETE FROM talks WHERE id = 'a'", []).unwrap();
        assert_eq!(disk.query_row("SELECT count(*) FROM exchanges", [], |row| row.get::<_, i64>(0)), Ok(0));
        drop(memory);
        let bytes = std::fs::read(&file).unwrap();
        assert!(!bytes.windows(9).any(|part| part == b"Et demain"));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_base_from_a_later_version_is_left_alone() {
        let later = Connection::open_in_memory().unwrap();
        later.execute_batch("PRAGMA user_version = 9").unwrap();
        assert!(open(later).is_err());
    }

    #[test]
    fn a_question_waits_fails_and_is_given_back() {
        stay_in_memory();
        let id = format!("test-{}", new_id());
        let config = Config { assistant: "openai".into(), ..Config::default() };
        let first = ask(&id, "Un", vec![]).unwrap();
        assert!(ask(&id, "Deux", vec![]).is_none());
        assert!(titles().iter().any(|title| title.id == id && title.text == "Un"));
        assert_eq!(give_up(&id).unwrap().question, "Un");
        // Nobody waits for it any more: nothing is asked, nothing is kept.
        answer(&id, first, &config);
        assert!(view(&id).is_empty());

        add(&id, &exchange("Trois"), Conversation::default(), false);
        assert_eq!(view(&id).exchanges.len(), 1);
        assert!(matching("rois").contains(&id) && matching("réponse").is_empty() || matching("ponse").contains(&id));
        assert!(matching("%").is_empty() && matching("_").is_empty());
        erase(&id).unwrap();
        assert!(view(&id).is_empty() && !titles().iter().any(|title| title.id == id));
    }

    #[test]
    fn a_trace_keeps_the_loud_parts() {
        assert!(trace(&[]).is_empty());
        let mut levels = vec![0.0; 300];
        levels[150] = 0.8;
        let trace = trace(&levels);
        assert_eq!((trace.len(), trace.iter().max()), (15, Some(&80)));
    }

    #[test]
    fn days_follow_the_calendar() {
        assert_eq!(days(1970, 1, 1), 0);
        assert_eq!(days(2026, 12, 18), 20_805);
        assert_eq!(days(2024, 3, 1) - days(2024, 2, 28), 2);
        assert_eq!(days(2027, 1, 1) - days(2026, 12, 31), 1);
    }
}
