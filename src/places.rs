//! Where the user left the bar and the window, in `places.json` next to
//! `config.toml`. Not settings: nobody writes them by hand, and losing them is fine.

use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::config;

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Places {
    /// Bottom centre of the bar, in physical pixels.
    pub bar: Option<(i32, i32)>,
    /// A point of the screen the island is on, and its middle.
    pub island: Option<(i32, i32)>,
    /// Left, top, width and height of the conversation, in logical pixels.
    pub panel: Option<[f32; 4]>,
    /// It no longer stays above the other windows.
    pub unpinned: bool,
    /// The side of the window was closed.
    pub side_closed: bool,
    /// The first launch was shown.
    pub welcomed: bool,
}

static WRITING: Mutex<()> = Mutex::new(());

/// A demo shows things where they start.
fn in_demo() -> bool {
    std::env::var_os("NOTCHVOX_DEMO").is_some()
}

fn file() -> PathBuf {
    config::dir().join("places.json")
}

pub fn read() -> Places {
    if in_demo() {
        return Places::default();
    }
    std::fs::read(file()).ok().and_then(|text| serde_json::from_slice(&text).ok()).unwrap_or_default()
}

pub fn change(change: impl FnOnce(&mut Places)) {
    if in_demo() {
        return;
    }
    let _writing = WRITING.lock();
    let before = read();
    let mut places = before;
    change(&mut places);
    if places != before
        && let Ok(text) = serde_json::to_vec(&places)
    {
        // Next time it starts in its usual place: not worth a message.
        let _ = std::fs::create_dir_all(config::dir()).and_then(|()| std::fs::write(file(), text));
    }
}
