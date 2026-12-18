//! Last touch on a dictation, on this PC: snippets and dictionary replacements.

use std::collections::BTreeMap;

use serde::Serialize;

/// A line of `dictionary.txt`: `term`, or `heard -> written`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Entry {
    pub term: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replacement: Option<String>,
}

pub fn parse_dictionary(text: &str) -> Vec<Entry> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|line| {
            let (term, replacement) = match line.split_once("->") {
                Some((from, to)) => (from.trim(), Some(to.trim()).filter(|t| !t.is_empty())),
                None => (line, None),
            };
            (!term.is_empty()).then(|| Entry { term: term.into(), replacement: replacement.map(String::from) })
        })
        .collect()
}

pub fn polish(text: &str, snippets: &BTreeMap<String, String>, dictionary: &[Entry]) -> String {
    let text = text.trim();
    // The cleanup may have added a full stop to a trigger said on its own.
    let alone = text.trim_end_matches(['.', '!', '?', '…']).trim_end();
    if let Some((_, full)) = snippets.iter().find(|(trigger, _)| same(trigger.trim(), alone)) {
        return full.clone();
    }
    let mut out = text.to_string();
    for (trigger, full) in snippets {
        out = replace_word(&out, trigger.trim(), full);
    }
    for entry in dictionary {
        if let Some(to) = &entry.replacement {
            out = replace_word(&out, &entry.term, to);
        }
    }
    out
}

fn same(a: &str, b: &str) -> bool {
    !a.is_empty() && a.to_lowercase() == b.to_lowercase()
}

/// Replaces whole words, ignoring case.
fn replace_word(text: &str, word: &str, with: &str) -> String {
    if word.is_empty() {
        return text.to_string();
    }
    let inside = |c: char| c.is_alphanumeric() || c == '_';
    let count = word.chars().count();
    let mut out = String::with_capacity(text.len());
    let mut before = None;
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        // Compare slices of the text itself: lowercasing can change byte offsets.
        let end = rest.char_indices().nth(count).map_or(rest.len(), |(at, _)| at);
        let free = !before.is_some_and(inside) && !rest[end..].chars().next().is_some_and(inside);
        if free && same(&rest[..end], word) {
            out.push_str(with);
            before = rest[..end].chars().last();
            rest = &rest[end..];
        } else {
            out.push(first);
            before = Some(first);
            rest = &rest[first.len_utf8()..];
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snippets() -> BTreeMap<String, String> {
        [("ma signature".to_string(), "Cordialement,\nKev".to_string())].into()
    }

    #[test]
    fn reads_the_dictionary() {
        let entries = parse_dictionary("# noms\nChloé\n\n btp crm -> btp-crm \n-> rien\nvide ->");
        let pairs: Vec<_> = entries.iter().map(|e| (e.term.as_str(), e.replacement.as_deref())).collect();
        assert_eq!(pairs, [("Chloé", None), ("btp crm", Some("btp-crm")), ("vide", None)]);
    }

    #[test]
    fn a_trigger_alone_gives_the_snippet() {
        assert_eq!(polish("Ma signature.", &snippets(), &[]), "Cordialement,\nKev");
        assert_eq!(polish("Merci, ma signature", &snippets(), &[]), "Merci, Cordialement,\nKev");
    }

    #[test]
    fn replaces_whole_words_only() {
        let dictionary = parse_dictionary("btw -> au fait\nétat -> État");
        assert_eq!(polish("BTW je sors, obtwd", &snippets(), &dictionary), "au fait je sors, obtwd");
        // Characters whose lowercase has another length must not shift anything.
        assert_eq!(polish("İİİ état btw", &snippets(), &dictionary), "İİİ État au fait");
    }
}
