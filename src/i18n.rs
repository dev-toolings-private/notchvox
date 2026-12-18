//! Every text shown to the user, one file per language in `locales/`.
//!
//! `t!("bar.dictate")` is a text of the current language, and
//! `t!("key.saved", name = provider)` fills its `{name}`. A language is added with
//! its file and a line in `LANGUAGES`; a test checks that no text is missing.

use std::collections::HashMap;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use windows::Win32::Globalization::GetUserDefaultUILanguage;

pub struct Language {
    /// As in `config.toml`.
    pub id: &'static str,
    /// In that language: whoever looks for it may not read the current one.
    pub name: &'static str,
    texts: &'static str,
}

pub const LANGUAGES: [Language; 2] = [
    Language { id: "fr", name: "Français", texts: include_str!("../locales/fr.toml") },
    Language { id: "en", name: "English", texts: include_str!("../locales/en.toml") },
];
const FRENCH: usize = 0;
const ENGLISH: usize = 1;

/// Of `LANGUAGES`.
static CURRENT: AtomicUsize = AtomicUsize::new(FRENCH);

type Texts = HashMap<String, &'static str>;

static TEXTS: LazyLock<Vec<Texts>> = LazyLock::new(|| LANGUAGES.iter().map(|l| read(l.texts)).collect());

/// `[bar] dictate = "…"` is known as `bar.dictate`.
fn read(file: &str) -> Texts {
    let tables: toml::Table = file.parse().expect("a file of locales/ is not valid");
    let mut texts = Texts::new();
    for (group, entries) in tables {
        for (name, text) in entries.as_table().into_iter().flatten() {
            let text = text.as_str().expect("a text of locales/ is not a text");
            texts.insert(format!("{group}.{name}"), Box::leak(text.to_string().into_boxed_str()));
        }
    }
    texts
}

/// The language of the setting, or Windows' when it is empty.
pub fn choose(setting: &str) {
    let at = LANGUAGES.iter().position(|l| l.id == setting).unwrap_or_else(of_windows);
    CURRENT.store(at, Ordering::Relaxed);
}

fn of_windows() -> usize {
    // SAFETY: no precondition. The low ten bits are the language, the others its country.
    let language = unsafe { GetUserDefaultUILanguage() } & 0x3ff;
    if language == 0x0c { FRENCH } else { ENGLISH }
}

pub fn text(key: &str) -> &'static str {
    TEXTS[CURRENT.load(Ordering::Relaxed)].get(key).copied().unwrap_or_else(|| {
        debug_assert!(false, "no text for {key}");
        "?"
    })
}

pub fn fill(key: &str, values: &[(&str, String)]) -> String {
    let mut filled = String::new();
    let mut rest = text(key);
    // In one pass: a value that contains « {name} » is left alone.
    while let Some((before, after)) = rest.split_once('{') {
        let Some((name, next)) = after.split_once('}') else { break };
        filled += before;
        filled += values.iter().find(|(n, _)| *n == name).map_or("?", |(_, value)| value);
        rest = next;
    }
    filled + rest
}

/// « 1.2 » is written « 1,2 » in French.
pub fn decimal(number: String) -> String {
    if CURRENT.load(Ordering::Relaxed) == FRENCH { number.replace('.', ",") } else { number }
}

/// The name on the key, for `Maj` or `Espace`.
pub fn key(name: &'static str) -> &'static str {
    match name {
        "Maj" => text("keys.shift"),
        "Espace" => text("keys.space"),
        "Échap" => text("keys.escape"),
        other => other,
    }
}

#[macro_export]
macro_rules! t {
    ($key:literal) => {
        $crate::i18n::text($key)
    };
    ($key:literal, $($name:ident = $value:expr),+ $(,)?) => {
        $crate::i18n::fill($key, &[$((stringify!($name), $value.to_string())),+])
    };
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn names(text: &str) -> BTreeSet<&str> {
        text.split('{').skip(1).filter_map(|part| part.split_once('}').map(|(name, _)| name)).collect()
    }

    #[test]
    fn every_language_has_every_text() {
        let reference = &TEXTS[FRENCH];
        for (language, texts) in LANGUAGES.iter().zip(TEXTS.iter()) {
            let keys = |t: &Texts| t.keys().cloned().collect::<BTreeSet<_>>();
            let (ours, theirs) = (keys(reference), keys(texts));
            assert_eq!(
                ours.symmetric_difference(&theirs).collect::<Vec<_>>(),
                Vec::<&String>::new(),
                "{}",
                language.id
            );
            for (key, text) in texts {
                assert!(!text.trim().is_empty(), "{} {key}", language.id);
                assert_eq!(names(text), names(reference[key]), "{} {key}", language.id);
            }
        }
    }

    /// The code asks for nothing that is missing, and the files keep nothing unused.
    #[test]
    fn the_code_and_the_files_agree() {
        let mut asked = BTreeSet::new();
        for file in std::fs::read_dir("src").unwrap() {
            let path = file.unwrap().path();
            if path.ends_with("i18n.rs") {
                continue;
            }
            let code = std::fs::read_to_string(path).unwrap();
            for (at, _) in code.match_indices("t!(") {
                let rest = code[at + 3..].trim_start();
                // Another macro, whose name ends with « t ».
                if code[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_') {
                    continue;
                }
                if let Some(key) = rest.strip_prefix('"').and_then(|r| r.split_once('"')).map(|(key, _)| key) {
                    asked.insert(key.to_string());
                }
            }
        }
        for effort in &crate::agent::EFFORTS {
            asked.extend([format!("effort.{}", effort.id), format!("effort.{}_says", effort.id)]);
        }
        for provider in &crate::cloud::PROVIDERS {
            asked.extend(provider.questions.iter().map(|(_, _, says)| says.to_string()));
        }
        asked.extend(["keys.shift", "keys.space", "keys.escape"].map(String::from));
        let written: BTreeSet<String> = TEXTS[FRENCH].keys().cloned().collect();
        assert_eq!(asked.difference(&written).collect::<Vec<_>>(), Vec::<&String>::new(), "missing");
        assert_eq!(written.difference(&asked).collect::<Vec<_>>(), Vec::<&String>::new(), "unused");
    }

    #[test]
    fn values_take_their_place_once() {
        assert_eq!(fill("key.of", &[("name", "{name}".into())]), "Clé {name}");
    }
}
