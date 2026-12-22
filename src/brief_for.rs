//! The model a prepared task is for, and how the task is written for it. `tools::scout`
//! brings facts; they are laid out here, so another model takes no other search.
//!
//! What each model wants comes from the guides of its maker, read on 2026-12-21:
//! - Opus, Fable, Sonnet: platform.claude.com, « Prompting Claude Opus 5.6 », « … Fable 5.2 »,
//!   « … Sonnet 5.6 » and « Prompting best practices » (XML tags);
//! - Astra, Sol: developers.openai.com, « Using GPT-6.3 », « Using GPT-6.2 » and « Rethinking
//!   skills and prompts for GPT-6 Astra »; learn.chatgpt.com, « Best practices » (the parts).
//!
//! OpenAI has no such guide for Terra and Luna. Theirs is deduced from the tasks its « Model
//! selection » page gives them: narrow, with a result that is clear or can be checked.

use crate::t;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Family {
    Claude,
    Gpt,
}

#[derive(Debug, PartialEq)]
pub struct Reader {
    /// As in `config.toml`.
    pub id: &'static str,
    pub name: &'static str,
    family: Family,
    /// What its guide says to add. Empty when it says to add nothing.
    work: &'static str,
    /// What it does with the questions the task leaves open.
    open: &'static str,
}

const DECIDE: &str = "Choose the most sensible option, and tell me what you chose:";
const ASK: &str = "Ask me about these before you start:";

/// The first of each family is the one its agent starts with.
pub const READERS: [Reader; 7] = [
    Reader { id: "opus", name: "Opus", family: Family::Claude, work: "", open: DECIDE },
    Reader {
        id: "fable",
        name: "Fable",
        family: Family::Claude,
        work: "Carry the task through to the end. Reading, editing the files it is about and running the tests \
               need no approval. Work through ordinary errors instead of stopping.",
        open: "Go on with everything that does not depend on these, and ask me about them:",
    },
    Reader {
        id: "sonnet",
        name: "Sonnet",
        family: Family::Claude,
        work: "Finish the whole task before you reply. Make the smallest change that fully does it, and suggest \
               any other change instead of making it. In your report, mention every change, and anything that \
               failed or that you did not test.",
        open: DECIDE,
    },
    Reader {
        id: "sol",
        name: "Sol",
        family: Family::Gpt,
        work: "Make reasonable choices that can be undone, and keep going. Stop only for a real change of scope, \
               or before something that cannot be undone. Reuse the code that exists; add a test only if this \
               change needs one. Before you finish, go through every part of this request.",
        open: DECIDE,
    },
    Reader {
        id: "astra",
        name: "Astra",
        family: Family::Gpt,
        work: "Run the result, look at it and fix what fails before you come back to me. Run only the tests this \
               change calls for. If something blocks one part, finish the others and say what is missing.",
        open: "These are yours to decide. Tell me what you chose:",
    },
    Reader {
        id: "terra",
        name: "Terra",
        family: Family::Gpt,
        work: "Keep to this one change. Verify it as described above before you finish.",
        open: ASK,
    },
    Reader {
        id: "luna",
        name: "Luna",
        family: Family::Gpt,
        work: "Do only what is described here. End with the list of the files you changed, and the result of the \
               verification.",
        open: ASK,
    },
];

impl Reader {
    /// What is special about the prompt it gets.
    pub fn says(&self) -> &'static str {
        match self.id {
            "opus" => t!("brief.opus"),
            "fable" => t!("brief.fable"),
            "sonnet" => t!("brief.sonnet"),
            "sol" => t!("brief.sol"),
            "astra" => t!("brief.astra"),
            "terra" => t!("brief.terra"),
            _ => t!("brief.luna"),
        }
    }
}

/// The model for that agent (« Claude », « codex »), or the last one chosen when the agent
/// takes models of any family. `chosen` is `Config::brief_for`.
pub fn reader(chosen: &[String], agent: Option<&str>) -> &'static Reader {
    let agent = agent.unwrap_or_default().to_lowercase();
    let family = [("claude", Family::Claude), ("codex", Family::Gpt)].into_iter().find(|(name, _)| agent.contains(name));
    let fits = |reader: &&Reader| family.is_none_or(|(_, family)| reader.family == family);
    let known = chosen.iter().filter_map(|id| READERS.iter().find(|reader| reader.id == id));
    known.chain(&READERS).find(fits).unwrap_or(&READERS[0])
}

/// `Config::brief_for` once that model is chosen: the last one first, one per family.
pub fn remember(chosen: &[String], new: &Reader) -> Vec<String> {
    let other = READERS.iter().filter(|reader| reader.family != new.family);
    let other = chosen.iter().find(|id| other.clone().any(|reader| reader.id == *id));
    std::iter::once(new.id.to_string()).chain(other.cloned()).collect()
}

/// What the scout found.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    goal: String,
    places: String,
    limits: String,
    check: String,
    open: String,
    new_look: bool,
}

impl Facts {
    /// An answer without these parts is kept whole, as the goal: the user reads it anyway.
    pub fn read(answer: &str) -> Self {
        let mut parts = ["Goal", "Where", "Limits", "Check", "Command", "Open", "New look"].map(|name| (name, String::new()));
        let mut at = 0;
        for line in answer.lines() {
            // « **Goal:** » is the same part.
            let bare = line.trim_start_matches(['*', '#', ' ']);
            let named = parts.iter().position(|(name, _)| {
                bare.strip_prefix(name).is_some_and(|rest| rest.trim_start_matches('*').starts_with(':'))
            });
            let line = match named {
                Some(part) => {
                    at = part;
                    bare[parts[part].0.len()..].trim_start_matches(['*', ':', ' '])
                }
                None => line.trim_end(),
            };
            parts[at].1 += line;
            parts[at].1.push('\n');
        }
        let [goal, places, limits, check, command, open, new_look] = parts.map(|(_, text)| text.trim().to_string());
        let check = if command.is_empty() { check } else { format!("{check}\nTo verify: {command}").trim().into() };
        Self { goal, places, limits, check, open, new_look: new_look.to_lowercase().starts_with("yes") }
    }

    /// The prompt for that model.
    pub fn write(&self, reader: &Reader) -> String {
        let mut goal = self.goal.clone();
        // The one sentence its guide says to put in the request itself.
        if self.new_look && reader.id == "opus" {
            goal += "\nMake visuals look better.";
        }
        let open = if self.open.is_empty() { String::new() } else { format!("{}\n{}", reader.open, self.open) };
        // In OpenAI's words, and in tags for Claude.
        let parts = [
            ("Goal", "goal", goal.as_str()),
            ("Context", "context", &self.places),
            ("Constraints", "constraints", &self.limits),
            ("Done when", "done_when", &self.check),
            ("Open points", "open_points", &open),
            ("How to work", "how_to_work", reader.work),
        ];
        let parts = parts.into_iter().filter(|(_, _, text)| !text.is_empty()).map(|(title, tag, text)| {
            match reader.family {
                Family::Claude => format!("<{tag}>\n{text}\n</{tag}>"),
                Family::Gpt => format!("## {title}\n{text}"),
            }
        });
        parts.collect::<Vec<_>>().join("\n\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANSWER: &str = "Goal: choose the shortcut in the settings.\nWhere:\n- `src/island.rs` (`first_free`): takes \
                          the keys\n- `src/config.rs` (`save`)\n\nCheck: the new shortcut works.\nCommand: `cargo test`\n\
                          Open:\n- What if it is taken?\nNew look: yes";

    fn by_id(id: &str) -> &'static Reader {
        READERS.iter().find(|reader| reader.id == id).unwrap()
    }

    #[test]
    fn each_family_has_its_layout() {
        let facts = Facts::read(ANSWER);
        assert_eq!(
            facts.write(by_id("opus")),
            "<goal>\nchoose the shortcut in the settings.\nMake visuals look better.\n</goal>\n\n<context>\n- \
             `src/island.rs` (`first_free`): takes the keys\n- `src/config.rs` (`save`)\n</context>\n\n<done_when>\nthe \
             new shortcut works.\nTo verify: `cargo test`\n</done_when>\n\n<open_points>\nChoose the most sensible option, and tell \
             me what you chose:\n- What if it is taken?\n</open_points>"
        );
        let luna = facts.write(by_id("luna"));
        assert!(luna.starts_with("## Goal\nchoose the shortcut in the settings.\n\n## Context\n- `src/island.rs`"));
        assert!(luna.contains("## Open points\nAsk me about these before you start:\n- What") && !luna.contains("visuals"));
        assert!(luna.contains("## Done when\n") && luna.contains("## How to work\nDo only what is described here."));
        // Nothing was said about limits.
        assert!(READERS.iter().all(|reader| !facts.write(reader).to_lowercase().contains("constraints")));
    }

    #[test]
    fn every_model_gets_its_own_prompt() {
        let facts = Facts::read(ANSWER);
        let prompts: std::collections::BTreeSet<String> = READERS.iter().map(|reader| facts.write(reader)).collect();
        assert_eq!(prompts.len(), READERS.len());
        // `cargo test every_model -- --nocapture` shows them.
        READERS.iter().for_each(|reader| println!("=== {}\n{}", reader.id, facts.write(reader)));
    }

    #[test]
    fn an_answer_is_read_even_when_it_is_not_as_asked() {
        let bold = Facts::read("**Goal:** a button\n## Where: - `a.rs`\n**Limits**: no new file");
        assert_eq!((bold.goal.as_str(), bold.places.as_str()), ("a button", "- `a.rs`"));
        assert_eq!((bold.limits.as_str(), bold.new_look), ("no new file", false));
        assert_eq!(Facts::read("I found nothing.\nSorry.").goal, "I found nothing.\nSorry.");
        // « Where » in a sentence is not a part.
        assert_eq!(Facts::read("Goal: know\nWhere it is").goal, "know\nWhere it is");
    }

    #[test]
    fn the_agent_in_front_decides_the_family() {
        let chosen = ["astra", "fable"].map(String::from);
        let id = |agent| reader(&chosen, agent).id;
        assert_eq!((id(Some("Claude")), id(Some("codex")), id(Some("grok")), id(None)), ("fable", "astra", "astra", "astra"));
        // Nothing chosen yet, or a name that is not one.
        let wrong = ["gemini".to_string()];
        assert_eq!((reader(&[], Some("claude")).id, reader(&wrong, Some("Codex")).id), ("opus", "sol"));
        assert_eq!(remember(&chosen, by_id("opus")), ["opus", "astra"]);
        assert_eq!(remember(&chosen, by_id("luna")), ["luna", "fable"]);
        assert_eq!(remember(&wrong, by_id("luna")), ["luna"]);
    }
}
