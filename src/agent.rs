//! Who answers the questions: an assistant installed on this PC, with the account
//! it is signed in to (`tools.rs`), else a cloud provider with the user's API key
//! (`cloud.rs`), else our own server. They can search the web, if the user lets
//! them, and nothing else: no file, no command.

use std::sync::RwLock;

use serde::{Deserialize, Serialize};

use crate::cloud::{self, Cloud, PROVIDERS};
use crate::config::Config;
use crate::i18n;
use crate::keys;
use crate::t;
use crate::tools::{Request, Tool, openai_name, openai_says};

pub struct Assistant {
    /// Name in `config.toml`.
    pub id: &'static str,
    name: &'static str,
    kind: Kind,
    /// The model to start with, while it is offered.
    prefers: &'static str,
    /// Can it search the web?
    pub web: bool,
}

enum Kind {
    Tool(Tool),
    /// Of `PROVIDERS`.
    Cloud(usize),
    Server,
}

/// In the order « Automatique » tries them: the accounts already paid for come
/// before the keys, which are billed per question.
pub const ASSISTANTS: [Assistant; 8] = [
    Assistant { id: "claude", name: "Claude", kind: Kind::Tool(Tool::Claude), prefers: "claude-opus-5-5", web: true },
    Assistant { id: "codex", name: "Codex", kind: Kind::Tool(Tool::Codex), prefers: "gpt-6.2-sol", web: true },
    Assistant { id: "grok", name: "Grok", kind: Kind::Tool(Tool::Grok), prefers: "grok-4.7", web: true },
    Assistant { id: "opencode", name: "OpenCode", kind: Kind::Tool(Tool::OpenCode), prefers: "", web: true },
    Assistant { id: "mistral", name: "Mistral", kind: Kind::Cloud(0), prefers: "", web: true },
    Assistant { id: "groq", name: "Groq", kind: Kind::Cloud(1), prefers: "", web: true },
    Assistant { id: "openai", name: "OpenAI", kind: Kind::Cloud(2), prefers: "gpt-6.2-sol", web: true },
    Assistant { id: "serveur", name: "", kind: Kind::Server, prefers: "", web: false },
];

/// How hard a model thinks. Its texts are `effort.<id>` and `effort.<id>_says`.
pub struct Effort {
    pub id: &'static str,
}

impl Effort {
    pub fn name(&self) -> &'static str {
        i18n::text(&format!("effort.{}", self.id))
    }

    pub fn says(&self) -> &'static str {
        i18n::text(&format!("effort.{}_says", self.id))
    }
}

pub const EFFORTS: [Effort; 5] = [
    Effort { id: "low" },
    Effort { id: "medium" },
    Effort { id: "high" },
    Effort { id: "xhigh" },
    Effort { id: "max" },
];

/// How fast a model answers, besides the usual speed. Faster costs more, so none is
/// ever chosen by itself.
pub const SPEEDS: [&str; 2] = ["fast", "ultrafast"];

/// Of `SPEEDS`, or empty for the usual one.
pub fn speed_name(speed: &str) -> &'static str {
    match speed {
        "fast" => t!("speed.fast"),
        "ultrafast" => t!("speed.ultrafast"),
        _ => t!("speed.normal"),
    }
}

#[derive(Clone)]
pub struct Model {
    pub id: String,
    pub name: String,
    pub says: String,
    /// Of `EFFORTS`, in that order. Empty when there is no choice.
    pub efforts: Vec<&'static str>,
    /// Of `SPEEDS`. Empty when it has only one.
    pub speeds: Vec<&'static str>,
    /// Title of its part of the list, when the list is long. Same parts are in a row.
    pub group: String,
    /// The one its assistant starts with.
    pub starts: bool,
}

impl Model {
    pub fn new(id: &str, name: &str, says: &str, efforts: &[String]) -> Self {
        let efforts = EFFORTS.iter().map(|e| e.id).filter(|id| efforts.iter().any(|e| e == id)).collect();
        Self {
            id: id.into(),
            name: name.into(),
            says: says.into(),
            efforts,
            speeds: vec![],
            group: String::new(),
            starts: false,
        }
    }
}

/// The title of a part of a long list: a provider's name, or one of ours.
pub fn group_name(group: &str) -> String {
    match group {
        "group.free" => t!("group.free").to_string(),
        "group.older" => t!("group.older").to_string(),
        provider => provider.to_string(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State {
    /// Not installed, no key, or turned off.
    Absent,
    SignedOut,
    Ready,
}

#[derive(Clone)]
pub struct Found {
    pub state: State,
    pub models: Vec<Model>,
}

/// What the last look found, one per assistant. Empty until the first one.
static FOUND: RwLock<Vec<Found>> = RwLock::new(Vec::new());

pub fn found() -> Vec<Found> {
    FOUND.read().map(|found| found.clone()).unwrap_or_default()
}

/// Looks for every assistant at once. Takes up to a few seconds.
pub fn look(config: &Config) -> Vec<Found> {
    let found: Vec<Found> = std::thread::scope(|scope| {
        let looks: Vec<_> = ASSISTANTS.iter().map(|one| scope.spawn(|| one.look(config))).collect();
        let nothing = Found { state: State::Absent, models: vec![] };
        looks.into_iter().map(|look| look.join().unwrap_or(nothing.clone())).collect()
    });
    if let Ok(mut known) = FOUND.write() {
        known.clone_from(&found);
    }
    found
}

impl Assistant {
    pub fn name(&self) -> String {
        match self.kind {
            Kind::Tool(_) => self.name.to_string(),
            Kind::Cloud(_) => t!("key.of", name = self.name),
            Kind::Server => t!("server.mine").to_string(),
        }
    }

    pub fn says(&self) -> String {
        match self.kind {
            Kind::Tool(Tool::Claude) => t!("assistant.claude").to_string(),
            Kind::Tool(Tool::Codex) => t!("assistant.codex").to_string(),
            Kind::Tool(Tool::Grok) => t!("assistant.grok").to_string(),
            Kind::Tool(Tool::OpenCode) => t!("assistant.opencode").to_string(),
            Kind::Cloud(_) => t!("assistant.cloud", name = self.name),
            Kind::Server => t!("assistant.server").to_string(),
        }
    }

    /// The price of speed.
    pub fn speed_says(&self) -> &'static str {
        match self.kind {
            Kind::Tool(Tool::Claude) => t!("speed.claude_says"),
            _ => t!("speed.quota_says"),
        }
    }

    /// Paid per question, with the user's API key.
    pub fn by_key(&self) -> bool {
        matches!(self.kind, Kind::Cloud(_))
    }

    /// Absent, it can be installed. A key or a server has its own place in the settings.
    pub fn needs_installing(&self) -> bool {
        matches!(self.kind, Kind::Tool(_))
    }

    fn look(&self, config: &Config) -> Found {
        let ready = |is: bool| if is { State::Ready } else { State::Absent };
        match self.kind {
            Kind::Tool(tool) => tool.look(),
            Kind::Cloud(at) => {
                let provider = &PROVIDERS[at];
                let efforts: Vec<String> = provider.efforts.iter().map(|e| e.to_string()).collect();
                let model = |(id, name, says): &(&str, &str, &str)| Model::new(id, name, i18n::text(says), &efforts);
                let key = keys::get(provider.id, provider.variable);
                // Silent or refusing, it leaves the list we know: the question will tell why.
                let offered = key.as_ref().and_then(|key| Cloud::new(provider, key).models().ok()).unwrap_or_default();
                let models = if offered.is_empty() {
                    provider.questions.iter().map(model).collect()
                } else {
                    let model = |id: &String| Model::new(id, &openai_name(id), openai_says(id), &efforts);
                    offered.iter().map(model).collect()
                };
                Found { state: ready(key.is_some()), models }
            }
            Kind::Server => Found {
                state: ready(cloud::server_thinks(&config.server_url)),
                models: vec![Model::new("", "Gemma", &self.says(), &[])],
            },
        }
    }
}

/// Who to ask, and how. Made of the settings and of what is there.
#[derive(Clone)]
pub struct Asking {
    /// Of `ASSISTANTS`.
    pub who: Option<usize>,
    /// Not chosen by the user: another may take over.
    pub automatic: bool,
    pub models: Vec<Model>,
    pub model: String,
    /// Empty when the model has no choice.
    pub effort: String,
    /// Of `SPEEDS`. Empty for the usual speed.
    pub speed: String,
    pub web: bool,
}

impl Asking {
    pub fn new(config: &Config, found: &[Found]) -> Self {
        let chosen = ASSISTANTS.iter().position(|a| a.id == config.assistant);
        let who = chosen.or_else(|| found.iter().position(|f| f.state == State::Ready));
        let models = who.and_then(|at| found.get(at)).map(|f| f.models.clone()).unwrap_or_default();
        let (id, prefers) = who.map_or(("", ""), |at| (ASSISTANTS[at].id, ASSISTANTS[at].prefers));
        let offered = |wanted: &&str| models.iter().any(|m| m.id == **wanted);
        let model = match config.models.get(id) {
            // Maybe one this version does not list: the assistant will tell.
            Some(wanted) => wanted.clone(),
            None => Some(prefers)
                .filter(offered)
                .or(models.iter().find(|m| m.starts).or(models.first()).map(|m| m.id.as_str()))
                .unwrap_or(prefers)
                .to_string(),
        };
        let wanted = config.efforts.get(id).map_or("low", String::as_str);
        let effort = match models.iter().find(|m| m.id == model) {
            Some(known) => known.efforts.iter().find(|e| **e == wanted).or(known.efforts.first()).copied(),
            None => config.efforts.get(id).map(String::as_str),
        };
        let effort = effort.unwrap_or_default().to_string();
        let offers = |speed: &&String| models.iter().any(|m| m.id == model && m.speeds.contains(&speed.as_str()));
        let speed = config.speeds.get(id).filter(offers).cloned().unwrap_or_default();
        let web = config.web && who.is_none_or(|at| ASSISTANTS[at].web);
        Self { who, automatic: chosen.is_none(), models, model, effort, speed, web }
    }

    pub fn can_search(&self) -> bool {
        self.who.is_some_and(|at| ASSISTANTS[at].web)
    }

    fn known(&self) -> Option<&Model> {
        self.models.iter().find(|m| m.id == self.model)
    }

    pub fn model_name(&self) -> String {
        self.known().map_or(self.model.clone(), |m| m.name.clone())
    }

    /// The model, or who has it when it has no name. Empty for nobody.
    pub fn name(&self) -> String {
        let model = self.model_name();
        if model.is_empty() { self.who.map_or(String::new(), |at| ASSISTANTS[at].name()) } else { model }
    }

    pub fn effort_name(&self) -> &'static str {
        EFFORTS.iter().find(|e| e.id == self.effort).map_or("", Effort::name)
    }

    /// The speeds of the chosen model, besides the usual one.
    pub fn speeds(&self) -> Vec<&'static str> {
        self.known().map(|m| m.speeds.clone()).unwrap_or_default()
    }

    /// The efforts of the chosen model.
    pub fn efforts(&self) -> Vec<&'static Effort> {
        let offered = self.known().map(|m| m.efforts.as_slice()).unwrap_or_default();
        EFFORTS.iter().filter(|e| offered.contains(&e.id)).collect()
    }
}

/// The assistant is missing or signed out: `command` is what the user runs.
#[derive(Debug)]
pub struct SignInRequired {
    pub title: &'static str,
    pub help: String,
    /// Empty when there is nothing to run.
    pub command: &'static str,
}

impl std::fmt::Display for SignInRequired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.help)
    }
}

impl std::error::Error for SignInRequired {}

/// Why a question got no answer, as shown to the user.
#[derive(Clone)]
pub struct Failure {
    pub title: &'static str,
    pub text: String,
    /// A command that fixes it, to copy into a terminal.
    pub command: Option<&'static str>,
}

impl From<anyhow::Error> for Failure {
    fn from(err: anyhow::Error) -> Self {
        match err.downcast_ref::<SignInRequired>() {
            Some(e) => Self {
                title: e.title,
                text: e.help.clone(),
                command: Some(e.command).filter(|command| !command.is_empty()),
            },
            None => Self { title: t!("answer.failed"), text: format!("{err:#}"), command: None },
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Source {
    pub title: String,
    pub url: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Reply {
    pub text: String,
    pub sources: Vec<Source>,
}

/// What was said, so that another assistant can take over midway.
#[derive(Clone, Default)]
pub struct Conversation {
    turns: Vec<(String, String)>,
    /// The assistant that has it all, and its own name for this conversation.
    session: Option<(usize, String)>,
    /// The model of the last answer.
    by: String,
    /// What it could not do as asked.
    note: Option<&'static str>,
}

/// Past exchanges told again to whoever does not keep them.
const MEMORY: usize = 10;
/// Gemma has less room.
const SERVER_MEMORY: usize = 4;

impl Conversation {
    /// One that took place before.
    pub fn of(turns: Vec<(String, String)>) -> Self {
        Self { turns, ..Self::default() }
    }

    pub fn by(&self) -> &str {
        &self.by
    }

    pub fn note(&self) -> Option<&'static str> {
        self.note
    }

    /// Blocking: run it off the UI thread.
    pub fn ask(&mut self, question: &str, config: &Config) -> anyhow::Result<Reply> {
        let known = found();
        let mut found = if known.is_empty() { look(config) } else { known };
        loop {
            let asking = Asking::new(config, &found);
            let Some(who) = asking.who else { return Err(nobody()) };
            match self.ask_one(who, question, &asking, config) {
                // It was signed in when we looked: the next one takes over.
                Err(err) if asking.automatic && err.is::<SignInRequired>() => {
                    found[who].state = State::SignedOut;
                    if let Ok(mut known) = FOUND.write() {
                        known.clone_from(&found);
                    }
                }
                other => return other,
            }
        }
    }

    fn ask_one(&mut self, who: usize, question: &str, asking: &Asking, config: &Config) -> anyhow::Result<Reply> {
        let system = system_prompt(asking.web, asking.can_search());
        self.note = None;
        let recent = |count: usize| &self.turns[self.turns.len().saturating_sub(count)..];
        let mut note = None;
        let (text, sources, session) = match ASSISTANTS[who].kind {
            Kind::Tool(tool) => {
                let session = self.session.as_ref().filter(|(with, _)| *with == who).map(|(_, id)| id.as_str());
                let told;
                let question = if session.is_some() || self.turns.is_empty() {
                    question
                } else {
                    told = with_the_start(recent(MEMORY), question);
                    &told
                };
                let answer = tool.ask(&Request {
                    model: &asking.model,
                    effort: &asking.effort,
                    speed: &asking.speed,
                    web: asking.web,
                    system: &system,
                    question,
                    session,
                })?;
                note = answer.note;
                (answer.text, vec![], answer.session)
            }
            Kind::Cloud(at) => {
                let provider = &PROVIDERS[at];
                let Some(key) = keys::get(provider.id, provider.variable) else {
                    return Err(SignInRequired {
                        title: t!("key.absent"),
                        help: t!("key.missing", name = provider.name),
                        command: "",
                    }
                    .into());
                };
                let cloud = Cloud::new(provider, &key);
                let (text, sources) =
                    cloud.answer(&asking.model, &asking.effort, asking.web, &system, recent(MEMORY), question)?;
                (text, sources, None)
            }
            Kind::Server => {
                (cloud::ask_server(&config.server_url, &system, recent(SERVER_MEMORY), question)?, vec![], None)
            }
        };
        let mut reply = split_sources(&text);
        for source in sources {
            if !reply.sources.iter().any(|s| s.url == source.url) {
                reply.sources.push(source);
            }
        }
        self.turns.push((question.to_string(), reply.text.clone()));
        self.session = session.map(|id| (who, id));
        self.by = asking.name();
        self.note = note;
        Ok(reply)
    }
}

fn nobody() -> anyhow::Error {
    SignInRequired {
        title: t!("assistant.nobody_title"),
        help: t!("assistant.nobody_help").into(),
        command: Tool::Claude.install(),
    }
    .into()
}

fn with_the_start(turns: &[(String, String)], question: &str) -> String {
    let mut told = String::from("Voici le début de notre conversation, que tu continues.\n");
    for (asked, answered) in turns {
        told += &format!("\nMoi : {asked}\nToi : {answered}\n");
    }
    told + "\nMa question maintenant : " + question
}

/// Drawn by `answer.rs`, in the colours of the app.
const DRAWINGS: &str = r##"Si l'utilisateur demande un schéma, un diagramme ou un dessin qui explique, dessine-le : un seul bloc ```svg, puis une ou deux phrases, sans répéter ce que le schéma montre. Jamais de schéma fait de caractères. Règles de ce SVG : viewBox="0 0 680 H", H ajusté au contenu, 20 de marge, pas de fond. Textes en fill="#e9e9ef", 15 px et font-weight 600 pour un nom, 12 px et fill="#a6a6b0" pour un détail. Boîtes en rect rx="10" fill="#3a3845" stroke="#5d5a6b" ; la plus importante en fill="#17435a" stroke="#2ba5e3" ; un groupe est un rect rx="14" sans fond, en pointillés stroke="#6d6a7c", son nom en haut à gauche à l'intérieur. Flèches droites ou à angle droit, stroke="#9b98a8" stroke-width="1.5", pointe par un marker placé dans defs. Une boîte mesure au moins 9 px par caractère de son texte le plus long, plus 32. Rien ne se chevauche, une flèche ne traverse ni texte ni boîte, son libellé est à côté d'elle. Dix boîtes au plus, des mots courts. Ni image, ni style, ni script, ni lien, ni foreignObject."##;

fn system_prompt(web: bool, can_search: bool) -> String {
    let search = match (web, can_search) {
        (true, _) => {
            "Utilise la recherche web pour tout fait récent, prix, actualité ou information vérifiable. \
             Après une recherche, termine par une ligne « Sources: » puis un lien Markdown par ligne, \
             et ne cite pas les sources ailleurs."
        }
        (false, true) => {
            "Tu ne peux pas chercher sur le web : si la réponse dépend d'un fait récent, dis-le, \
             et dis que la recherche web se réactive avec le bouton Web."
        }
        (false, false) => {
            "Tu ne peux pas chercher sur le web : si la réponse dépend d'un fait récent, dis-le, \
             et dis qu'un autre assistant, à choisir sous la question, pourrait chercher."
        }
    };
    format!(
        "Tu es Notchvox, un assistant vocal qui vit dans une petite barre flottante sur le bureau Windows. \
         L'utilisateur te parle à voix haute : sa question peut contenir des fautes de transcription, \
         devine l'intention. Réponds dans la langue de la question, en texte brut sans Markdown, \
         sauf le code et les commandes, entre accents graves, ou dans un bloc ``` s'ils ont plusieurs lignes, \
         en 2 à 5 phrases courtes, l'information utile d'abord. {DRAWINGS} {search} \
         L'utilisateur active ou coupe cette recherche quand il veut, même en pleine conversation : ce que tu \
         en as dit avant était juste, ne t'en excuse pas et n'en parle pas. Nous sommes le {}.",
        today()
    )
}

fn today() -> String {
    // Days since the Unix epoch -> civil date (Howard Hinnant's algorithm).
    let secs =
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Takes the final list of links out of the text: the panel shows it as buttons.
fn split_sources(answer: &str) -> Reply {
    let mut sources: Vec<Source> = Vec::new();
    let mut text = answer.trim();
    if let Some(at) = text.rfind("\nSources") {
        for line in text[at..].lines() {
            let link = line.split_once('[').and_then(|(_, rest)| rest.split_once("](http"));
            let Some((title, rest)) = link else { continue };
            let url = format!("http{}", rest.trim_end().strip_suffix(')').unwrap_or(rest));
            if !sources.iter().any(|s| s.url == url) {
                sources.push(Source { title: title.to_string(), url });
            }
        }
        if !sources.is_empty() {
            text = text[..at].trim_end();
        }
    }
    Reply { text: text.to_string(), sources }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn there(ready: &[&str]) -> Vec<Found> {
        let model = |id: &str, efforts: &[&str]| {
            Model::new(id, id, "", &efforts.iter().map(|e| e.to_string()).collect::<Vec<_>>())
        };
        ASSISTANTS
            .iter()
            .map(|a| Found {
                state: if ready.contains(&a.id) { State::Ready } else { State::Absent },
                models: vec![model("premier", &["medium", "max"]), model("gpt-6.2-sol", &["low", "high"])],
            })
            .collect()
    }

    #[test]
    fn the_first_one_ready_answers() {
        let mut config = Config::default();
        let who = |config: &Config, ready: &[&str]| {
            let asking = Asking::new(config, &there(ready));
            (asking.who.map(|at| ASSISTANTS[at].id), asking.model, asking.effort, asking.web)
        };
        let is = |id, model: &str, effort: &str, web| (Some(id), model.to_string(), effort.to_string(), web);
        assert_eq!(who(&config, &["openai", "codex"]), is("codex", "gpt-6.2-sol", "low", true));
        // « low » is not offered by that model: the first effort it has.
        assert_eq!(who(&config, &["grok"]), is("grok", "premier", "medium", true));
        assert_eq!(who(&config, &["serveur"]), is("serveur", "premier", "medium", false));
        assert_eq!(who(&config, &[]).0, None);

        // The first of the list is not always the one to start with.
        let mut found = there(&["opencode"]);
        found[3].models[1].starts = true;
        assert_eq!(Asking::new(&config, &found).model, "gpt-6.2-sol");

        // A chosen one is kept even when it is missing: it says why.
        config.assistant = "openai".into();
        config.models.insert("openai".into(), "futur".into());
        config.efforts.insert("openai".into(), "high".into());
        assert_eq!(who(&config, &["claude"]), is("openai", "futur", "high", true));
    }

    #[test]
    fn a_speed_is_only_for_the_models_that_have_it() {
        let mut found = there(&["claude"]);
        found[0].models[0].speeds = vec!["fast"];
        let mut config = Config::default();
        config.models.insert("claude".into(), "premier".into());
        assert_eq!(Asking::new(&config, &found).speed, "");
        config.speeds.insert("claude".into(), "fast".into());
        assert_eq!(Asking::new(&config, &found).speed, "fast");
        // Kept for later, but never asked of a model that does not offer it.
        config.models.insert("claude".into(), "gpt-6.2-sol".into());
        assert_eq!(Asking::new(&config, &found).speed, "");
    }

    #[test]
    fn another_assistant_gets_the_start_of_the_conversation() {
        let told = with_the_start(&[("Mon chien s'appelle Pixel.".into(), "Noté.".into())], "Son nom ?");
        assert!(told.contains("Moi : Mon chien s'appelle Pixel.\nToi : Noté.") && told.ends_with(": Son nom ?"));
    }

    #[test]
    fn the_prompt_follows_the_web_button() {
        assert!(system_prompt(true, true).contains("Sources:"));
        assert!(system_prompt(false, true).contains("bouton Web") && !system_prompt(false, false).contains("bouton"));
    }

    #[test]
    fn sources_leave_the_text() {
        let reply = split_sources(
            "Il fait doux.\n\nSources:\n- [Ouest-France – Météo [Lyon]](https://a.fr/x)\n- [Doublon](https://a.fr/x)\n- [B](https://b.fr/y_(z))",
        );
        assert_eq!(reply.text, "Il fait doux.");
        let urls: Vec<_> = reply.sources.iter().map(|s| s.url.as_str()).collect();
        assert_eq!(urls, ["https://a.fr/x", "https://b.fr/y_(z)"]);
    }

    #[test]
    fn a_text_without_links_is_left_alone() {
        let text = "Trois choses.\nSources d'énergie : le vent.";
        assert_eq!(split_sources(text), Reply { text: text.into(), sources: vec![] });
    }
}
