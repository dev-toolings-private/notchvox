//! Prototype. Carries out a spoken order on the window in front, in two ways:
//! - by reflex: a few verbs and the names in sight, understood here, at once;
//! - with a model of the user's provider, for everything else. It gets the names of the
//!   controls, not what fields contain, and chooses among `Act`s. When these names are not
//!   enough, and only if the user allowed it (`control_sees`), it also gets the texts and
//!   the drawings of the window: see `sight.rs`.
//!
//! The window is read while the user speaks, and `listener.rs` hears them.
//!
//! Whoever chose it, an act that sends, deletes, buys or signs waits for the user's
//! word (`risk`). Escape stops everything, and so does the mouse when the user takes it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail};
use serde_json::Value;

use crate::cloud::Cloud;
use crate::config::Config;
use crate::ear::{Ear, Sentences};
use crate::hands::{self, App, DRAWING, Eyes, KEYS, Open, Scene, Seeing, TEXT};
use crate::listener::{Heard, Known, Listener};
use crate::live::{Line, Live, Shown};
use crate::place::{self, Place};
use crate::win::Hwnd;
use crate::{context, journal, t};

const PROMPT: &str = include_str!("order_prompt.txt");
/// The rest of it, for a model that may see the window.
const SEEING: &str = include_str!("order_sight.txt");
/// How a model that reads the order answers, and how one that hears it does.
const IN_WRITING: &str = "Answer with one JSON object and nothing else:";
const BY_CALLING: &str = "You hear the order. Call the tool \"act\" at once, without a word before it. \
    Leave out \"done\" when it is true, and \"say\" when it is empty. The whole form is:";
/// Times a model may look at what it did and go on.
const ROUNDS: usize = 8;
/// Beyond, the list costs more time than it helps.
const CONTROLS: usize = 250;
/// An answer longer than this is not one for the bar.
const SAID: usize = 400;
/// An unanswered question is a no.
const PATIENCE: Duration = Duration::from_secs(20);
/// An app shows what an act changed.
const SETTLE: Duration = Duration::from_millis(150);
/// What was seen this long ago may have changed.
const FRESH: Duration = Duration::from_secs(3);
/// A model this slow will not answer.
const ANSWER: Duration = Duration::from_secs(15);
/// A started app shows its window.
const START: Duration = Duration::from_secs(5);
/// A hand that rests on the mouse moves it a little.
const HAND: i32 = 40;

const BROWSERS: [&str; 7] =
    ["chrome.exe", "msedge.exe", "firefox.exe", "brave.exe", "opera.exe", "vivaldi.exe", "arc.exe"];

#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    /// Numbers are those of `Scene::controls`.
    Click(usize),
    Select(usize),
    /// A drawing, and what the model says it does.
    Touch(usize, String),
    Write { into: Option<usize>, text: String },
    /// Of `hands::KEYS`, or said by the user.
    Press(&'static str),
    Scroll { down: bool },
    Launch(App),
    /// A window that is already open, and the name of its app.
    Show(Hwnd, String),
    /// An address or a few words, in a browser.
    Search(String),
    /// The model wants to see the window before it chooses.
    Look,
}

#[derive(Debug, PartialEq)]
pub enum Event {
    Doing(String),
    /// It waits for `Driving::answer`.
    Confirm(String),
    Done(String),
    Failed(String),
}

/// An order being carried out, seen from the bar.
pub struct Driving {
    events: Receiver<Event>,
    stop: Arc<AtomicBool>,
    word: Sender<bool>,
    /// The question it waits an answer to.
    pub asks: bool,
}

impl Driving {
    pub fn try_recv(&mut self) -> Option<Event> {
        let event = self.events.try_recv().ok()?;
        self.asks = matches!(event, Event::Confirm(_));
        Some(event)
    }

    pub fn answer(&mut self, yes: bool) {
        self.asks = false;
        let _ = self.word.send(yes);
    }
}

impl Drop for Driving {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

/// Reads that window while the user speaks, then carries out what `Listener` hears.
pub fn begin(window: Hwnd, config: Config, cloud: Option<Cloud>) -> (Driving, Listener) {
    let (events, seen) = channel();
    let (word, answers) = channel();
    let ((known, to_know), (to, heard)) = (channel(), channel());
    let line = cloud.as_ref().filter(|_| config.control == "model").and_then(Cloud::line);
    let live = line.map(|line| listen(line, config.control_sees));
    let listener = Listener::new(to_know, Ear::open(&config.language), live, to);
    let stop = Arc::new(AtomicBool::new(false));
    let mut hands = Hands {
        config,
        cloud,
        events: events.clone(),
        answers,
        stop: stop.clone(),
        spoken: Instant::now(),
        first: None,
        rounds: 0,
        mouse: hands::mouse(),
    };
    thread::spawn(move || {
        let result = hands.carry_out(window, known, &heard);
        // Nothing was said, or the user changed their mind.
        let Some(result) = result.transpose() else { return };
        hands.log(&result);
        let _ = events.send(match result {
            Ok(say) => Event::Done(say),
            Err(err) => Event::Failed(format!("{err:#}")),
        });
    });
    (Driving { events: seen, stop, word, asks: false }, listener)
}

/// Waits for the order, and tells meanwhile what is in the window: the names first, which are
/// enough for most orders, then the texts too. Alone, a few names would mislead.
fn order_in(
    scene: &mut Scene,
    seeing: &mut Option<Seeing>,
    heard: &Receiver<Heard>,
    tell: impl Fn(&Scene),
) -> Option<Heard> {
    if seeing.is_none() || !scene.is_bare() {
        tell(scene);
    }
    loop {
        if let Some(seeing) = seeing.take_if(|seeing| seeing.is_finished()) {
            scene.saw(seeing);
            tell(scene);
        }
        match heard.recv_timeout(Duration::from_millis(5)) {
            Ok(heard) => return Some(heard),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return None,
        }
    }
}

fn listen(line: Line, sees: bool) -> Live {
    let more = if sees { SEEING } else { "" };
    Live::open(line, PROMPT.replace(IN_WRITING, BY_CALLING) + more, sees)
}

/// The model that chooses the acts.
enum Mind {
    /// It heard the order.
    Live(Live),
    /// It gets it in writing.
    Cloud(Cloud),
}

struct Hands {
    config: Config,
    cloud: Option<Cloud>,
    events: Sender<Event>,
    answers: Receiver<bool>,
    stop: Arc<AtomicBool>,
    spoken: Instant,
    /// From the last word to the first act.
    first: Option<Duration>,
    rounds: usize,
    mouse: (i32, i32),
}

impl Hands {
    /// What to tell the user at the end: empty when what happened is enough, and nothing
    /// when there was no order.
    fn carry_out(
        &mut self,
        mut window: Hwnd,
        known: Sender<Known>,
        heard: &Receiver<Heard>,
    ) -> anyhow::Result<Option<String>> {
        let eyes = Eyes::open()?;
        let mut scene = eyes.look(window, &self.config.context_exclude)?;
        // On this PC only: a text in sight can be clicked by its name too.
        let mut seeing = scene.seeing();
        let (seen, windows, apps) = (Instant::now(), hands::open_windows(), hands::apps());
        let mut sees = self.config.control_sees && scene.is_bare();
        let tell = |scene: &Scene| {
            let sentences = sentences(&World::of(scene, &windows, &apps, false), &self.config.language);
            // Neither read nor worked by a model.
            let screen = (!scene.private).then(|| shown(scene, &windows, &[], sees));
            let _ = known.send(Known { sentences, screen });
        };
        // The user is still speaking.
        let Some(heard) = order_in(&mut scene, &mut seeing, heard, tell) else { return Ok(None) };
        (self.spoken, self.mouse) = (heard.spoken, hands::mouse());
        if let Some(words) = &heard.words {
            if seen.elapsed() > FRESH {
                (scene, seeing) = (eyes.look(window, &self.config.context_exclude)?, None);
            }
            let mut act = reflex(words, &World::of(&scene, &windows, &apps, false));
            if act.is_none() {
                match seeing {
                    Some(seeing) => scene.saw(seeing),
                    None => scene.see(),
                }
                act = reflex(words, &World::of(&scene, &windows, &apps, false));
            }
            if let Some(act) = act {
                self.does(&act, &scene, true)?;
                return Ok(Some(String::new()));
            }
        }
        if self.config.control != "model" {
            bail!(t!("order.not_understood"));
        }
        let mut mind = match (heard.live, self.cloud.clone()) {
            (Some(live), _) => Mind::Live(live),
            (None, Some(cloud)) => Mind::Cloud(cloud),
            (None, None) => bail!(t!("order.needs_key")),
        };
        // The one that reads the order has no eyes.
        let may_look = self.config.control_sees && matches!(mind, Mind::Live(_));
        sees &= may_look;
        let (words, mut plan) = (heard.words.as_deref(), heard.plan);
        let mut done: Vec<String> = Vec::new();
        while self.rounds < ROUNDS {
            // Wherever the model was led from.
            if scene.private {
                bail!(t!("order.private"));
            }
            self.rounds += 1;
            let answer = match plan.take() {
                Some(answer) => answer,
                None => self.decide(&mut mind, words, &scene, &done, sees)?,
            };
            let windows = hands::open_windows();
            let plan = read(&answer, &World::of(&scene, &windows, &apps, sees))?;
            self.still_wanted()?;
            if plan.acts.contains(&Act::Look) {
                // Once is enough: it already sees all there is.
                if !may_look || sees {
                    bail!(t!("order.not_understood"));
                }
                sees = true;
                scene = eyes.look(window, &self.config.context_exclude)?;
                scene.see();
                done.push(says(&Act::Look, &scene));
                continue;
            }
            for act in &plan.acts {
                self.does(act, &scene, false)?;
                done.push(says(act, &scene));
            }
            if plan.done || plan.acts.is_empty() {
                return Ok(Some(plan.say));
            }
            thread::sleep(SETTLE);
            window = Hwnd::of_another_app().unwrap_or(window);
            scene = eyes.look(window, &self.config.context_exclude)?;
            sees |= may_look && scene.is_bare();
            if sees {
                scene.see();
            }
        }
        bail!(t!("order.too_long"))
    }

    fn decide(
        &self,
        mind: &mut Mind,
        words: Option<&str>,
        scene: &Scene,
        done: &[String],
        sees: bool,
    ) -> anyhow::Result<String> {
        let windows = hands::open_windows();
        let live = match mind {
            Mind::Cloud(cloud) => return cloud.decide(PROMPT, &told(words, scene, &windows, done)),
            Mind::Live(live) => live,
        };
        let known = shown(scene, &windows, done, sees);
        if done.is_empty() { live.ask(known) } else { live.go_on(known) }
        let start = Instant::now();
        loop {
            match live.try_recv() {
                Some(answer) => return answer,
                None if start.elapsed() > ANSWER => bail!(t!("order.bad_answer")),
                None if self.stop.load(Ordering::SeqCst) => bail!(t!("order.stopped")),
                None => thread::sleep(Duration::from_millis(5)),
            }
        }
    }

    fn still_wanted(&self) -> anyhow::Result<()> {
        if self.stop.load(Ordering::SeqCst) {
            bail!(t!("order.stopped"));
        }
        let (x, y) = hands::mouse();
        if (x - self.mouse.0).abs() + (y - self.mouse.1).abs() > HAND {
            bail!(t!("order.hand_back"));
        }
        Ok(())
    }

    /// `said`: the user named this very act. A model that chose it is watched more closely.
    fn does(&mut self, act: &Act, scene: &Scene, said: bool) -> anyhow::Result<()> {
        if !said {
            self.still_wanted()?;
        }
        if self.stop.load(Ordering::SeqCst) {
            bail!(t!("order.stopped"));
        }
        let what = says(act, scene);
        let kinds: Vec<_> = scene.controls.iter().map(|c| (c.kind, c.name.as_str())).collect();
        let shell = || place::in_front(false) == Place::Shell;
        if risk(act, &kinds, said) || (matches!(act, Act::Press("enter")) && shell()) {
            self.ask(&what)?;
            // The answer may have been a click on the bar.
            hands::show(scene.window)?;
        }
        let _ = self.events.send(Event::Doing(what));
        self.first.get_or_insert_with(|| self.spoken.elapsed());
        match act {
            Act::Click(at) | Act::Touch(at, _) => scene.click(*at, false),
            Act::Select(at) => scene.click(*at, true),
            Act::Write { into, text } => scene.write(*into, text, &self.config).map(|_| ()),
            Act::Press(keys) => scene.press(keys),
            Act::Scroll { down } => scene.scroll(*down),
            Act::Show(window, _) => hands::show(*window),
            Act::Launch(app) => {
                hands::launch(app)?;
                if !said {
                    wait_for_another_window(scene.window);
                }
                Ok(())
            }
            Act::Search(text) => scene.search(text),
            Act::Look => Ok(()),
        }
    }

    fn ask(&mut self, what: &str) -> anyhow::Result<()> {
        // An answer to an earlier question is not one to this.
        while self.answers.try_recv().is_ok() {}
        let _ = self.events.send(Event::Confirm(what.to_string()));
        let start = Instant::now();
        loop {
            match self.answers.recv_timeout(Duration::from_millis(50)) {
                Ok(true) => break,
                Ok(false) | Err(RecvTimeoutError::Disconnected) => bail!(t!("order.stopped")),
                Err(RecvTimeoutError::Timeout) if self.stop.load(Ordering::SeqCst) => bail!(t!("order.stopped")),
                Err(RecvTimeoutError::Timeout) if start.elapsed() > PATIENCE => bail!(t!("order.no_answer")),
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
        // They may have used the mouse to answer.
        self.mouse = hands::mouse();
        Ok(())
    }

    /// Times only: neither the order nor a name.
    fn log(&self, result: &anyhow::Result<String>) {
        let way = if self.rounds == 0 { t!("order.by_reflex") } else { t!("order.by_model") };
        let first = self.first.map_or("–".into(), |first| format!("{} ms", first.as_millis()));
        let whole = format!("{} ms", self.spoken.elapsed().as_millis());
        let end = if result.is_ok() { "ok" } else { "–" };
        journal::note(t!("order.log", way = way, first = first, whole = whole, rounds = self.rounds, end = end));
    }
}

fn wait_for_another_window(before: Hwnd) {
    let start = Instant::now();
    while start.elapsed() < START && Hwnd::of_another_app().is_none_or(|now| now == before) {
        thread::sleep(Duration::from_millis(50));
    }
    thread::sleep(SETTLE);
}

fn says(act: &Act, scene: &Scene) -> String {
    let name = |at: usize| scene.controls.get(at).map_or("", |c| c.name.as_str());
    match act {
        Act::Click(at) => t!("order.click", name = name(*at)),
        Act::Select(at) => t!("order.select", name = name(*at)),
        Act::Touch(_, name) if name.is_empty() => t!("order.click", name = t!("order.drawing")),
        Act::Touch(_, name) => t!("order.click", name = name),
        Act::Write { .. } => t!("order.write").into(),
        Act::Press(keys) => t!("order.press", keys = keys),
        Act::Scroll { .. } => t!("order.scroll").into(),
        Act::Launch(app) => t!("order.open", name = app.name),
        Act::Show(_, name) => t!("order.open", name = name),
        Act::Search(text) => t!("order.search", text = text),
        Act::Look => t!("order.look").into(),
    }
}

// ------------------------------------------------------------------ the risk

/// Words of buttons that do what cannot be undone, in both languages, as `plain` writes them.
const RISKY: &str = "envoyer|envoie|envoi|send|submit|soumettre|supprimer|supprime|delete|effacer|erase|remove|retirer|\
    corbeille|trash|payer|paiement|pay|acheter|buy|commander|order|checkout|publier|publish|post|poster|tweeter|\
    confirmer|confirm|valider|approuver|approve|accepter|accept|autoriser|allow|desinstaller|uninstall|installer|\
    install|vider|empty|reinitialiser|reset|fusionner|merge|push|deployer|deploy|transferer|transfer|virement|partager|\
    share|deconnexion|deconnecter|logout|quitter|redemarrer|restart|eteindre|shutdown|abonner|subscribe|resilier|signer|sign";
const PROGRAMS: [&str; 10] = [".exe", ".msi", ".bat", ".cmd", ".ps1", ".vbs", ".js", ".lnk", ".scr", ".reg"];

/// Must the user agree first? `said`: they named this very act.
fn risk(act: &Act, controls: &[(&str, &str)], said: bool) -> bool {
    let risky = |name: &str| plain(name).split(' ').any(|word| RISKY.split('|').any(|risky| risky.trim() == word));
    match act {
        Act::Click(at) | Act::Select(at) => controls.get(*at).is_none_or(|(kind, name)| match *kind {
            // A file, a mail, a tab: their name is what they are about, not what they do.
            "item" => PROGRAMS.iter().any(|end| name.to_lowercase().ends_with(end)),
            "tab" | "field" => false,
            _ => risky(name),
        }),
        // Only the model's word says what it does. Without one, nothing does.
        Act::Touch(_, name) => name.is_empty() || risky(name),
        Act::Press("enter") => !said,
        Act::Press(keys) => matches!(*keys, "delete" | "alt+f4"),
        // One letter misheard is another site. And a page could have a model carry something
        // out in an address.
        Act::Search(text) => is_address(text.trim()) || (!said && text.contains(['?', '&', '=', '%', '/'])),
        _ => false,
    }
}

// ---------------------------------------------------------------- the reflex

/// What the words may be about.
struct World<'a> {
    controls: Vec<(&'a str, &'a str)>,
    windows: &'a [Open],
    apps: &'a [App],
    browser: bool,
    /// The model was given what was only seen, not named.
    sees: bool,
}

impl<'a> World<'a> {
    fn of(scene: &'a Scene, windows: &'a [Open], apps: &'a [App], sees: bool) -> Self {
        Self {
            controls: scene.controls.iter().map(|c| (c.kind, c.name.as_str())).collect(),
            windows,
            apps,
            browser: BROWSERS.contains(&scene.app.as_str()),
            sees,
        }
    }

    /// An app by its name: its window, else the app itself.
    fn app(&self, wanted: &str) -> Option<Act> {
        self.opened(wanted).or_else(|| self.installed(wanted))
    }

    fn opened(&self, wanted: &str) -> Option<Act> {
        let open = best(self.windows.iter().map(|w| w.app.as_str()), wanted, 75);
        // Several windows of one app: the last one used comes first.
        let open = open.or_else(|| self.windows.iter().position(|w| plain(&w.app) == wanted));
        open.map(|at| Act::Show(self.windows[at].window, self.windows[at].app.clone()))
    }

    fn installed(&self, wanted: &str) -> Option<Act> {
        best(self.apps.iter().map(|a| a.name.as_str()), wanted, 55).map(|at| Act::Launch(self.apps[at].clone()))
    }

    fn control(&self, wanted: &str) -> Option<usize> {
        let (kind, wanted) = kind_said(wanted);
        // A kind that does not fit keeps its place, so that numbers stay right.
        let fits = |its: &str| its != TEXT && kind.is_none_or(|kind| kind == its);
        let named = best(self.controls.iter().map(|(its, name)| if fits(its) { name } else { "" }), wanted, 45);
        // Else a text in sight, whatever it is, but only when it starts with these words:
        // a sentence that holds them somewhere is about something else.
        let texts = || self.controls.iter().map(|(its, name)| if *its == TEXT { name } else { "" });
        named.or_else(|| best(texts(), wanted, 65))
    }
}

/// Orders that are the same everywhere: in French, in English, and what they press.
/// Written as they are said: `ear.rs` listens for them too.
const PHRASES: [(&str, &str, &str); 22] = [
    ("nouvel onglet|ouvre un nouvel onglet|ouvre un onglet", "new tab|open a new tab", "ctrl+t"),
    ("ferme l'onglet|ferme cet onglet|fermer l'onglet", "close the tab|close this tab|close tab", "ctrl+w"),
    ("rouvre l'onglet|rouvre le dernier onglet", "reopen the tab", "ctrl+shift+t"),
    ("onglet suivant", "next tab", "ctrl+tab"),
    ("onglet précédent", "previous tab", "ctrl+shift+tab"),
    ("retour|reviens|reviens en arrière|page précédente", "go back|back", "alt+left"),
    ("avance|page suivante", "go forward|forward", "alt+right"),
    ("actualise|rafraîchis|recharge|actualise la page|recharge la page", "refresh|reload", "f5"),
    ("tout en haut|va tout en haut|remonte tout en haut", "go to the top", "ctrl+home"),
    ("tout en bas|va tout en bas|descends tout en bas", "go to the bottom", "ctrl+end"),
    ("copie|copie ça", "copy|copy that", "ctrl+c"),
    ("coupe|coupe ça", "cut", "ctrl+x"),
    ("colle|colle ça", "paste", "ctrl+v"),
    ("annule|annule ça", "undo", "ctrl+z"),
    ("rétablis|refais", "redo", "ctrl+y"),
    ("sélectionne tout|tout sélectionner", "select all", "ctrl+a"),
    ("enregistre|sauvegarde", "save", "ctrl+s"),
    ("entrée|appuie sur entrée", "press enter|enter", "enter"),
    ("ferme la fenêtre|ferme cette fenêtre", "close the window|close this window", "alt+f4"),
    ("agrandis|agrandis la fenêtre|plein écran", "maximize", "win+up"),
    ("monte le son|plus fort", "volume up|louder", "volumeup"),
    ("baisse le son|moins fort", "volume down|quieter", "volumedown"),
];
/// In French, then in English.
type Said = [&'static str; 2];
const DOWN: Said = [
    "descends|descend|plus bas|défile|scrolle|descends un peu|défile vers le bas|vers le bas",
    "scroll|scroll down",
];
const UP: Said = ["remonte|monte|plus haut|remonte un peu|défile vers le haut|vers le haut", "scroll up"];

const CLICK: Said =
    ["clique sur|cliquer sur|clic sur|clique|appuie sur|choisis|coche|décoche", "click on|click|press|tap"];
const SELECT: Said = ["sélectionne", "select"];
const OPEN: Said = ["ouvre|ouvrir|lance|lancer|démarre", "open|launch|start"];
const SHOW: Said = ["va sur|va dans|vas sur|passe sur|bascule sur|affiche|montre|reviens sur", "go to|switch to|show"];
/// Between the verb and the name, for the ear.
const LINKS: Said = [
    "le|la|les|l'|un|une|le bouton|l'onglet|le lien|la case|le dossier|le fichier|le champ|le menu",
    "the|the button|the tab|the link|the menu",
];
/// Words of a name that are enough to say it.
const SHORT_NAME: usize = 3;
/// Beyond, names are sentences.
const LONG_NAME: usize = 6;

/// What `reflex` understands here, for the ear.
fn sentences(world: &World, language: &str) -> Sentences {
    let language = language.trim().to_lowercase();
    let at = match language.get(..2) {
        Some("fr") => 0,
        Some("en") => 1,
        // The verbs are not known in the others: a model will do.
        _ => return Sentences::default(),
    };
    let list = |all: &'static str| all.split('|').map(String::from);
    let mut names: Vec<String> = Vec::new();
    let only = |seen: bool| world.controls.iter().filter(move |(kind, _)| [TEXT, DRAWING].contains(kind) == seen);
    let controls = only(false).take(CONTROLS).chain(only(true)).map(|(_, name)| *name);
    let apps = world.apps.iter().map(|app| app.name.as_str());
    for name in controls.chain(world.windows.iter().map(|w| w.app.as_str())).chain(apps) {
        // « Budget 2026.txt » is said « budget 2026 », or « budget ».
        let name = name.rsplit_once('.').filter(|(_, end)| (2..=4).contains(&end.len())).map_or(name, |(name, _)| name);
        let spoken = name.replace(|c: char| !c.is_alphanumeric() && c != '\'' && c != '’' && c != '-', " ");
        let words: Vec<&str> = spoken.split_whitespace().collect();
        let short = (1..words.len()).take(SHORT_NAME).map(|count| words[..count].join(" "));
        names.extend(short.filter(|name| name.chars().count() > 3));
        if (1..=LONG_NAME).contains(&words.len()) {
            names.push(words.join(" "));
        }
    }
    names.sort_unstable();
    names.dedup();
    let phrases = PHRASES.iter().flat_map(|(fr, en, _)| list([fr, en][at]));
    Sentences {
        whole: phrases.chain(list(DOWN[at])).chain(list(UP[at])).collect(),
        verbs: [CLICK, SELECT, OPEN, SHOW].iter().flat_map(|verbs| list(verbs[at])).collect(),
        links: list(LINKS[at]).collect(),
        names,
    }
}

const WRITE: Said = ["écris|tape|saisis", "write|type"];
const SEARCH: Said = ["cherche|recherche", "search for|search"];

/// What the words clearly ask, or nothing: better slow than wrong.
fn reflex(words: &str, world: &World) -> Option<Act> {
    let said = without_manners(&plain(words));
    let is = |lists: Said| lists.iter().any(|list| list.split('|').any(|phrase| plain(phrase) == said));
    if is(DOWN) || is(UP) {
        return Some(Act::Scroll { down: is(DOWN) });
    }
    if let Some((_, _, keys)) = PHRASES.iter().find(|(fr, en, _)| is([*fr, *en])) {
        return Some(Act::Press(keys));
    }
    let after = |verbs: Said| {
        let mut verbs = verbs.iter().flat_map(|list| list.split('|')).map(plain);
        let verb = verbs.find(|verb| said.strip_prefix(verb.as_str()).is_some_and(|rest| rest.starts_with(' ')))?;
        let rest = without_article(said[verb.len()..].trim());
        (!rest.is_empty()).then_some((verb.split(' ').next()?.to_string(), rest.to_string()))
    };
    if let Some((_, wanted)) = after(CLICK) {
        return world.control(&wanted).map(Act::Click);
    }
    if let Some((_, wanted)) = after(SELECT) {
        return world.control(&wanted).map(Act::Select);
    }
    if let Some((_, wanted)) = after(OPEN) {
        return world.app(&wanted).or_else(|| world.control(&wanted).map(Act::Click));
    }
    if let Some((_, wanted)) = after(SHOW) {
        // « va sur github.com »: the dots are gone from `wanted`.
        let last = words.split_whitespace().last().unwrap_or_default().trim_end_matches(['.', '!', '?', ',']);
        if world.browser && is_address(last) {
            return Some(Act::Search(last.to_lowercase()));
        }
        // « Va dans les paramètres » is about those of the app, when it has some.
        let there = || world.control(&wanted).map(Act::Click);
        return world.opened(&wanted).or_else(there).or_else(|| world.installed(&wanted));
    }
    if let Some((verb, wanted)) = after(WRITE) {
        // « Écris un mail à Paul » is a task, not a text.
        const TASKS: &str = "mail|message|reponse|texte|lettre|email|reply|letter|a|to|dans|in|que|sur";
        let first = wanted.split(' ').next()?;
        let text = after_word(words, &verb)?;
        // « … dans le champ message »: the end is not a part of the text.
        let elsewhere = [" dans le ", " dans la ", " dans l ", " in the "].iter().any(|place| wanted.contains(place));
        let task = elsewhere || TASKS.split('|').any(|task| task == first);
        return (!task).then_some(Act::Write { into: None, text });
    }
    if let Some((verb, _)) = after(SEARCH).filter(|_| world.browser) {
        return after_word(words, &verb).map(|text| Act::Search(text.trim_end_matches(['.', '!']).to_string()));
    }
    None
}

/// `example.com`, without a path: nothing of the user's goes with it.
fn is_address(word: &str) -> bool {
    let parts: Vec<&str> = word.split('.').collect();
    let named = |part: &&str| !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    parts.len() >= 2 && parts.iter().all(named) && parts.last().is_some_and(|end| end.len() >= 2)
}

/// The text as it was said, after that word.
fn after_word(words: &str, verb: &str) -> Option<String> {
    let mut rest = words;
    loop {
        let word = rest.split_whitespace().next()?;
        let next = &rest[rest.find(word)? + word.len()..];
        if plain(word) == verb {
            let text = next.trim_start_matches([' ', ':', ',', '«', '"', '\u{a0}']).trim_end_matches([' ', '»', '"', '\u{a0}']);
            return (!text.is_empty()).then(|| text.to_string());
        }
        rest = next;
    }
}

/// Small letters, no accents, no signs: what is left of a name once it is spoken.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for letter in text.chars().flat_map(char::to_lowercase) {
        match letter {
            'à' | 'â' | 'ä' | 'á' | 'ã' => out.push('a'),
            'é' | 'è' | 'ê' | 'ë' => out.push('e'),
            'î' | 'ï' | 'í' => out.push('i'),
            'ô' | 'ö' | 'ó' => out.push('o'),
            'ù' | 'û' | 'ü' | 'ú' => out.push('u'),
            'ç' => out.push('c'),
            'ñ' => out.push('n'),
            'œ' => out.push_str("oe"),
            'æ' => out.push_str("ae"),
            letter if letter.is_alphanumeric() => out.push(letter),
            _ => out.push(' '),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn without_manners(said: &str) -> String {
    const BEFORE: [&str; 16] = [
        "euh", "alors", "bon", "ok", "notchvox", "s il te plait", "est ce que tu peux", "tu peux", "peux tu",
        "je veux que tu", "maintenant", "please", "can you", "could you", "now", "et",
    ];
    const AFTER: [&str; 5] = ["s il te plait", "please", "maintenant", "now", "merci"];
    let mut said = said;
    while let Some(rest) = BEFORE.iter().find_map(|word| said.strip_prefix(word)?.strip_prefix(' ')) {
        said = rest;
    }
    while let Some(rest) = AFTER.iter().find_map(|word| said.strip_suffix(word)?.strip_suffix(' ')) {
        said = rest;
    }
    said.to_string()
}

fn without_article(wanted: &str) -> &str {
    const ARTICLES: [&str; 16] =
        ["le", "la", "les", "l", "un", "une", "des", "du", "mon", "ma", "mes", "cette", "ce", "the", "a", "my"];
    ARTICLES.iter().find_map(|word| wanted.strip_prefix(word)?.strip_prefix(' ')).unwrap_or(wanted)
}

/// « le bouton Enregistrer » is a button named « Enregistrer ».
fn kind_said(wanted: &str) -> (Option<&'static str>, &str) {
    const KINDS: [(&str, &str); 9] = [
        ("bouton", "button"),
        ("button", "button"),
        ("onglet", "tab"),
        ("lien", "link"),
        ("case", "checkbox"),
        ("dossier", "item"),
        ("fichier", "item"),
        ("champ", "field"),
        ("menu", "menu"),
    ];
    KINDS
        .iter()
        .find_map(|(word, kind)| Some((Some(*kind), without_article(wanted.strip_prefix(word)?.strip_prefix(' ')?))))
        .unwrap_or((None, wanted))
}

/// The only name that fits, or nothing when two do as well.
fn best<'a>(names: impl Iterator<Item = &'a str>, wanted: &str, least: u32) -> Option<usize> {
    let mut scores: Vec<(u32, usize)> = names.enumerate().map(|(at, name)| (fits(&plain(name), wanted), at)).collect();
    scores.sort_by(|a, b| b.cmp(a));
    let (score, at) = *scores.first()?;
    let next = scores.get(1).map_or(0, |(score, _)| *score);
    (score >= least && score >= next + 5).then_some(at)
}

/// How well a name answers to what was said, out of 100.
fn fits(name: &str, wanted: &str) -> u32 {
    if name.is_empty() || wanted.chars().count() < 2 {
        return 0;
    }
    if name == wanted {
        return 100;
    }
    let count = |text: &str| text.split(' ').count();
    // The more a name says besides, the less it was meant.
    let besides = (count(name).saturating_sub(count(wanted)) as u32).min(15);
    let spaced = format!(" {name} ");
    if spaced.starts_with(&format!(" {wanted} ")) {
        return 80 - besides;
    }
    // One or two letters misheard, in a word long enough to tell.
    let letters = wanted.chars().count();
    if letters >= 5 && distance(name, wanted) <= letters / 6 + 1 {
        return 75;
    }
    if spaced.contains(&format!(" {wanted} ")) {
        return 65 - besides;
    }
    if wanted.split(' ').all(|word| spaced.contains(&format!(" {word} "))) {
        return 55 - besides;
    }
    0
}

fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, x) in a.chars().enumerate() {
        let mut corner = std::mem::replace(&mut row[0], i + 1);
        for (j, y) in b.iter().enumerate() {
            let change = corner + usize::from(x != *y);
            corner = row[j + 1];
            row[j + 1] = change.min(row[j] + 1).min(corner + 1);
        }
    }
    row[b.len()]
}

// ----------------------------------------------------------------- the model

/// What a model that hears is given of the screen. `sees`: also what Windows does not name.
fn shown(scene: &Scene, windows: &[Open], done: &[String], sees: bool) -> Shown {
    let mut text = told(None, scene, windows, done);
    if !sees {
        return Shown { text, board: None };
    }
    text.push_str("\n<window>\n");
    for (at, seen) in scene.controls.iter().enumerate() {
        let ((x, y), its) = (scene.whereabouts(seen), clean(&seen.name));
        match seen.kind {
            TEXT => text.push_str(&format!("{at} ({x},{y}) {its}\n")),
            DRAWING => text.push_str(&format!("{at} ({x},{y}) drawing\n")),
            _ => {}
        }
    }
    text.push_str("</window>");
    Shown { text, board: scene.board() }
}

/// Without what looks like a key, nor signs that would end our own marks.
fn clean(text: &str) -> String {
    context::redact(&text.replace(['<', '>', '\n', '\r'], " "))
}

/// What the model is told. Names only: neither titles nor what fields contain.
fn told(words: Option<&str>, scene: &Scene, windows: &[Open], done: &[String]) -> String {
    let mut open: Vec<&str> = windows.iter().map(|w| w.app.as_str()).collect();
    open.dedup();
    let named = scene.controls.iter().enumerate().filter(|(_, control)| ![TEXT, DRAWING].contains(&control.kind));
    let controls = named.take(CONTROLS).map(|(at, control)| {
        let here = if control.focused { " (the user is there)" } else { "" };
        format!("{at} {} {}{here}", control.kind, clean(&control.name))
    });
    // A model that hears needs no words.
    let order = words.map_or(String::new(), |words| format!("<order>{}</order>\n", words.replace(['<', '>'], " ")));
    format!(
        "{order}<app>{}</app>\n<open>{}</open>\n<done>{}</done>\n<controls>\n{}\n</controls>",
        scene.app,
        open.join(", "),
        done.iter().map(|act| clean(act)).collect::<Vec<_>>().join("; "),
        controls.collect::<Vec<_>>().join("\n"),
    )
}

#[derive(Debug, PartialEq)]
struct Plan {
    acts: Vec<Act>,
    done: bool,
    say: String,
}

/// A model may answer anything: only what is known, and in sight, becomes an act.
fn read(answer: &str, world: &World) -> anyhow::Result<Plan> {
    let bad = || t!("order.bad_answer");
    let json = answer.get(answer.find('{').context(bad())?..=answer.rfind('}').context(bad())?).context(bad())?;
    let answer: Value = serde_json::from_str(json).context(bad())?;
    let act = |act: &Value| -> anyhow::Result<Act> {
        let number = |field: &str| {
            let at = act[field].as_u64().context(bad())? as usize;
            // Only what it was given.
            let given = match world.controls.get(at) {
                Some((kind, _)) if [TEXT, DRAWING].contains(kind) => world.sees,
                Some(_) => at < CONTROLS,
                None => false,
            };
            if given { Ok(at) } else { Err(anyhow::anyhow!(bad())) }
        };
        let text = |field: &str| act[field].as_str().filter(|text| !text.trim().is_empty()).context(bad());
        Ok(match act["do"].as_str().unwrap_or_default() {
            "look" => Act::Look,
            "click" | "select" if number("on").is_ok_and(|at| world.controls[at].0 == DRAWING) => {
                let name = clean(act["name"].as_str().unwrap_or_default().trim());
                Act::Touch(number("on")?, name.chars().take(60).collect())
            }
            "click" => Act::Click(number("on")?),
            "select" => Act::Select(number("on")?),
            "write" => {
                let into = if act["into"].is_null() { None } else { Some(number("into")?) };
                Act::Write { into, text: text("text")?.to_string() }
            }
            "press" => {
                let keys = text("keys")?.to_lowercase();
                Act::Press(KEYS.iter().find(|known| **known == keys).context(bad())?)
            }
            "scroll" => Act::Scroll { down: act["to"] != "up" },
            "open" => {
                let name = text("app")?;
                world.app(&plain(name)).with_context(|| t!("order.no_app", name = name))?
            }
            "search" if world.browser => Act::Search(text("text")?.to_string()),
            _ => bail!(bad()),
        })
    };
    let acts = answer["acts"].as_array().map_or(&[][..], Vec::as_slice);
    Ok(Plan {
        acts: acts.iter().map(act).collect::<anyhow::Result<_>>()?,
        done: answer["done"].as_bool().unwrap_or(true),
        say: answer["say"].as_str().unwrap_or_default().chars().take(SAID).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The settings of a user who wants orders.
    fn turned_on() -> Config {
        Config { control: "model".into(), ..Config::default() }
    }

    const CONTROLS_SEEN: [(&str, &str); 12] = [
        ("tab", "Boîte de réception (3)"),
        ("button", "Nouveau message"),
        ("button", "Envoyer"),
        ("link", "Paramètres"),
        ("item", "Rapport 2026.pdf"),
        ("item", "Supprimer les doublons.docx"),
        ("button", "Fermer"),
        ("button", "Fermer"),
        ("field", "Rechercher"),
        ("item", "setup.exe"),
        ("item", "Téléchargements"),
        ("menu", "Fichier"),
    ];

    fn apps() -> Vec<App> {
        ["Slack", "Google Chrome", "Bloc-notes", "Visual Studio Code", "Visual Studio Installer"].map(App::named).to_vec()
    }

    fn windows() -> Vec<Open> {
        let open = |at: isize, app: &str| Open { window: Hwnd::numbered(at), app: app.into() };
        vec![open(1, "Chrome"), open(2, "Orca"), open(3, "Chrome")]
    }

    fn understood(words: &str) -> Option<Act> {
        let (windows, apps) = (windows(), apps());
        reflex(words, &world(&CONTROLS_SEEN, &windows, &apps, true))
    }

    #[test]
    fn clear_orders_need_no_model() {
        let launch = |name: &str| Some(Act::Launch(App::named(name)));
        let search = |text: &str| Some(Act::Search(text.into()));
        for (words, act) in [
            ("Descends.", Some(Act::Scroll { down: true })),
            ("Euh, remonte un peu s'il te plaît.", Some(Act::Scroll { down: false })),
            ("Ouvre un nouvel onglet.", Some(Act::Press("ctrl+t"))),
            ("Annule ça !", Some(Act::Press("ctrl+z"))),
            ("Clique sur Nouveau message.", Some(Act::Click(1))),
            ("Clique sur le bouton Envoyer", Some(Act::Click(2))),
            ("Va dans les paramètres", Some(Act::Click(3))),
            ("Sélectionne le fichier rapport 2026", Some(Act::Select(4))),
            ("Ouvre téléchargement", Some(Act::Click(10))),
            ("Clique sur le menu Fichier", Some(Act::Click(11))),
            ("Ouvre Slack", launch("Slack")),
            ("Lance le bloc-notes", launch("Bloc-notes")),
            ("Peux-tu ouvrir Orca ?", Some(Act::Show(Hwnd::numbered(2), "Orca".into()))),
            ("Va sur Chrome", Some(Act::Show(Hwnd::numbered(1), "Chrome".into()))),
            ("Va sur github.com.", search("github.com")),
            ("Cherche la météo à Lyon.", search("la météo à Lyon")),
            ("Écris : Bonjour à tous.", Some(Act::Write { into: None, text: "Bonjour à tous.".into() })),
        ] {
            assert_eq!(understood(words), act, "{words}");
        }
    }

    /// What the ear may hear must mean something here, whatever the name.
    #[test]
    fn the_ear_only_listens_for_what_is_understood() {
        let (windows, apps) = (windows(), apps());
        let world = world(&CONTROLS_SEEN, &windows, &apps, true);
        for language in ["fr", "en-US"] {
            let ours = sentences(&world, language);
            for words in &ours.whole {
                assert!(reflex(words, &world).is_some(), "{words}");
            }
            for verb in &ours.verbs {
                assert_eq!(reflex(&format!("{verb} Nouveau message"), &world).is_some(), true, "{verb}");
            }
            for link in &ours.links {
                assert!(reflex(&format!("{} {link} Bloc-notes", ours.verbs[0]), &world).is_none());
            }
            for name in ["Rapport 2026", "Rapport", "Boîte de réception", "Nouveau message", "Chrome", "Slack"] {
                assert!(ours.names.iter().any(|known| known == name), "{name}");
            }
        }
        assert!(sentences(&world, "").whole.is_empty() && sentences(&world, "es").names.is_empty());
    }

    fn world<'a>(controls: &[(&'a str, &'a str)], windows: &'a [Open], apps: &'a [App], browser: bool) -> World<'a> {
        World { controls: controls.to_vec(), windows, apps, browser, sees: false }
    }

    /// What was only seen: a chat that describes nothing but its own three buttons.
    const SEEN: [(&str, &str); 7] = [
        ("button", "Fermer"),
        (TEXT, "# général"),
        (TEXT, "Rejoindre"),
        (DRAWING, ""),
        (TEXT, "La réunion est déplacée à jeudi 14 h, en salle Bleue."),
        (TEXT, "Fermer le salon"),
        (TEXT, "Envoyer"),
    ];

    #[test]
    fn a_text_in_sight_is_clicked_by_its_name() {
        let world = world(&SEEN, &[], &[], false);
        for (words, act) in [
            ("Clique sur Rejoindre", Some(Act::Click(2))),
            ("Va dans général", Some(Act::Click(1))),
            // What Windows names comes first.
            ("Clique sur Fermer", Some(Act::Click(0))),
            // A sentence that happens to hold the word.
            ("Clique sur jeudi", None),
        ] {
            assert_eq!(reflex(words, &world), act, "{words}");
        }
        assert!(risk(&Act::Click(6), &SEEN, true), "to send still waits for a yes");
        assert!(sentences(&world, "fr").names.iter().any(|name| name == "Rejoindre"));
    }

    #[test]
    fn what_was_only_seen_needs_the_users_permission() {
        let world = |sees| World { sees, ..world(&SEEN, &[], &[], false) };
        let click = |act: &str, sees| read(&format!(r#"{{"acts":[{act}]}}"#), &world(sees)).map(|plan| plan.acts);
        let touch = r#"{"do":"click","on":3,"name":"Réglages"}"#;
        for act in [r#"{"do":"click","on":2}"#, touch, r#"{"do":"write","into":1,"text":"a"}"#] {
            assert!(click(act, false).is_err(), "{act}");
            assert!(click(act, true).is_ok(), "{act}");
        }
        assert!(click(r#"{"do":"click","on":0}"#, false).is_ok());
        assert_eq!(click(touch, true).unwrap(), [Act::Touch(3, "Réglages".into())]);
        assert_eq!(click(r#"{"do":"look"}"#, false).unwrap(), [Act::Look]);
    }

    /// An order from its first answer to its last, in a real window. Gives what the
    /// listener was told to ask the model with, then what the model was told as it went on,
    /// and how that ended.
    fn led(
        controls: &'static [(&str, &str, u32)],
        sees: bool,
        first: &'static str,
        then: &'static str,
    ) -> (Vec<Shown>, Vec<Shown>, String) {
        let (line, seen) = crate::live::tests::provider(vec![then]);
        let ((events, _events), (_word, answers)) = (channel(), channel());
        let ((known, to_know), (to, heard)) = (channel::<Known>(), channel());
        let mut end = String::new();
        let mut before = Vec::new();
        hands::tests::with_window(controls, |window| {
            let _turn = context::one_at_a_time();
            let live = Some(listen(line, sees));
            // As the listener does: it only answers about a window it was told of.
            let listener = thread::spawn(move || {
                let mut known = to_know.iter().map(|known| known.screen.unwrap());
                let mut all: Vec<Shown> = known.next().into_iter().collect();
                to.send(Heard { spoken: Instant::now(), words: None, plan: Some(first.into()), live }).unwrap();
                all.extend(known);
                all
            });
            let mut hands = Hands {
                config: Config { control_sees: sees, ..turned_on() },
                cloud: None,
                events,
                answers,
                stop: Arc::default(),
                spoken: Instant::now(),
                first: None,
                rounds: 0,
                mouse: hands::mouse(),
            };
            end = match hands.carry_out(window, known, &heard) {
                Ok(say) => say.unwrap(),
                Err(err) => format!("{err:#}"),
            };
            before = listener.join().unwrap();
        });
        let after = seen.join().unwrap().into_iter().filter_map(|event| {
            let content = &event["item"]["content"];
            let board = content[1]["image_url"].as_str().map(|_| vec![]);
            Some(Shown { text: content[0]["text"].as_str()?.into(), board })
        });
        (before, after.collect(), end)
    }

    const LOOK: &str = r#"{"acts":[{"do":"look"}],"done":false}"#;
    const ANSWER: &str = r#"{"acts":[],"say":"À 14 h."}"#;
    /// Enough of them for names to do, most of the time.
    const MANY: [(&str, &str, u32); 13] = [("BUTTON", "Enregistrer", 0); 13];

    fn is_shown(told: &Shown) -> bool {
        told.text.contains("<window>") || told.board.is_some()
    }

    #[test]
    fn a_window_is_only_shown_to_a_model_that_asks() {
        let (before, after, end) = led(&MANY, true, LOOK, ANSWER);
        assert_eq!(end, "À 14 h.");
        assert!(!before.is_empty() && !before.iter().any(is_shown), "names first");
        assert!(after.len() == 1 && is_shown(&after[0]), "then what it asked for");
    }

    #[test]
    fn a_window_that_describes_nothing_is_shown_at_once() {
        let (before, after, end) = led(&[("BUTTON", "Fermer", 0)], true, ANSWER, ANSWER);
        assert!(before.len() == 1 && is_shown(&before[0]));
        assert_eq!((after.len(), end.as_str()), (0, "À 14 h."));
    }

    #[test]
    fn without_permission_no_window_is_shown() {
        for controls in [&MANY[..], &MANY[..1]] {
            let (before, after, end) = led(controls, false, LOOK, ANSWER);
            assert_eq!(end, t!("order.not_understood"));
            assert!(!before.is_empty() && !before.iter().chain(&after).any(is_shown));
        }
    }

    #[test]
    fn a_drawing_is_worth_what_the_model_says_of_it() {
        let risky = |name: &str| risk(&Act::Touch(3, name.into()), &SEEN, false);
        assert!(!risky("Réglages") && !risky("Couper le micro"));
        assert!(risky("Supprimer le message") && risky(""), "nobody knows what it does");
    }

    #[test]
    fn a_model_that_hears_is_told_to_call() {
        assert!(PROMPT.contains(IN_WRITING));
    }

    #[test]
    fn what_is_not_clear_is_left_to_the_model() {
        for words in [
            // Two buttons of that name.
            "Clique sur Fermer",
            "Écris un mail à Paul pour lui dire que c'est bon",
            "Ouvre Slack et réponds à Paul",
            "Écris bonjour à tous dans le champ message",
            "Clique sur Partager",
            "Ouvre Visual Studio",
            "Quel temps fait-il ?",
            "",
        ] {
            assert_eq!(understood(words), None, "{words}");
        }
    }

    #[test]
    fn what_cannot_be_undone_waits_for_the_user() {
        let risky = |act: Act, said| risk(&act, &CONTROLS_SEEN, said);
        assert!(risky(Act::Click(2), true) && risky(Act::Click(2), false));
        assert!(risky(Act::Click(9), true), "a program");
        assert!(risky(Act::Click(99), true), "out of sight");
        // A file about deleting is only a file.
        assert!(!risky(Act::Click(5), false) && !risky(Act::Click(1), false));
        assert!(risky(Act::Press("enter"), false) && !risky(Act::Press("enter"), true));
        assert!(risky(Act::Press("delete"), false) && risky(Act::Press("alt+f4"), true));
        assert!(risky(Act::Search("github.com".into()), true) && !risky(Act::Search("météo à Lyon".into()), false));
        assert!(risky(Act::Search("evil.com/?q=secret".into()), false));
    }

    #[test]
    fn a_model_only_gets_what_is_known_and_in_sight() {
        let (windows, apps) = (windows(), apps());
        let world =
            |browser| world(&CONTROLS_SEEN, &windows, &apps, browser);
        let plan = read(
            "```json\n{\"acts\":[{\"do\":\"click\",\"on\":1},{\"do\":\"write\",\"text\":\"Salut\"},\
             {\"do\":\"open\",\"app\":\"slack\"}],\"done\":false}\n```",
            &world(false),
        )
        .unwrap();
        let write = Act::Write { into: None, text: "Salut".into() };
        assert_eq!(plan.acts, [Act::Click(1), write, Act::Launch(App::named("Slack"))]);
        assert!(!plan.done && plan.say.is_empty());
        for wrong in [
            "désolé",
            "}{",
            r#"{"acts":[{"do":"click","on":12}]}"#,
            r#"{"acts":[{"do":"click","on":-1}]}"#,
            r#"{"acts":[{"do":"press","keys":"win+r"}]}"#,
            r#"{"acts":[{"do":"press","keys":"alt+f4"}]}"#,
            r#"{"acts":[{"do":"run","command":"format c:"}]}"#,
            r#"{"acts":[{"do":"open","app":"powershell -c x"}]}"#,
            // Not in a browser.
            r#"{"acts":[{"do":"search","text":"x"}]}"#,
        ] {
            assert!(read(wrong, &world(false)).is_err(), "{wrong}");
        }
        assert!(read(r#"{"acts":[{"do":"search","text":"x"}]}"#, &world(true)).is_ok());
    }

    #[test]
    fn names_are_compared_as_they_are_spoken() {
        assert_eq!(plain("L'Œuvre « Été-2026 » !"), "l oeuvre ete 2026");
        assert_eq!((distance("slack", "slak"), distance("", "abc"), distance("abc", "abc")), (1, 3, 0));
        assert!(fits("parametres", "parametre") > 70 && fits("fermer", "ferme") > 70);
        assert_eq!(fits("ok", "o"), 0);
        assert_eq!(fits("nouveau dossier", "supprimer"), 0);
    }

    /// Where an order of the bench is given, what is said, and what must come out of it.
    const BENCH: [(&str, &str, &str); 20] = [
        ("explorer", "Descends", "scroll down"),
        ("explorer", "Ouvre le dossier Photos", "click Photos"),
        ("explorer", "Sélectionne le fichier facture", "select Facture mars"),
        ("explorer", "Ouvre le bloc-notes", "open Bloc-notes"),
        ("explorer", "Trouve-moi le document qui parle du budget et ouvre-le", "click Budget 2026"),
        ("explorer", "Trie les fichiers par date", "click Trier|click Modifié le"),
        ("explorer", "Crée un nouveau dossier", "click Nouveau"),
        ("chrome", "Ouvre un nouvel onglet", "press ctrl+t"),
        ("chrome", "Va sur github.com", "search github.com"),
        ("chrome", "Cherche la météo à Lyon", "search la météo à Lyon|search météo à Lyon"),
        ("chrome", "Clique sur Paramètres", "click Paramètres"),
        ("chrome", "Clique sur le bouton Envoyer", "click Envoyer"),
        ("chrome", "Remonte", "scroll up"),
        ("chrome", "Écris bonjour à tous dans le champ message", "write \"bonjour à tous\" in Message|click Message, write \"bonjour à tous\" in Message"),
        ("chrome", "Mets le titre à réunion de lundi et choisis la priorité haute", "write \"réunion de lundi\" in Titre, click Haute"),
        ("chrome", "Je voudrais changer de langue", "click Langue"),
        ("chrome", "Montre-moi la suite de la liste", "click Page suivante"),
        ("Orca", "Va sur Chrome", "open Chrome"),
        ("Orca", "Descends", "scroll down"),
        ("Orca", "Annule ça", "press ctrl+z"),
    ];

    /// For `acts_for_real`: its sounds follow those of `BENCH`.
    const ACTS: [(&str, &str, &str); 7] = [
        ("explorer", "Ouvre le dossier Photos", "no"),
        ("explorer", "Reviens", "no"),
        ("explorer", "Crée un nouveau dossier qui s'appelle Vacances", "yes"),
        ("chrome", "Mets réunion de lundi dans le titre et choisis la priorité haute", "no"),
        ("chrome", "Écris bonjour à tous dans le champ message", "no"),
        ("chrome", "Clique sur Envoyer", "no"),
        ("chrome", "Clique sur Envoyer", "yes"),
    ];

    /// For `sees_for_real`, on a page that is one single drawing: what must be clicked, what
    /// the answer must hold, or what must be typed. Its sounds follow those of `ACTS`.
    const SIGHTS: [(&str, &str, &str); 10] = [
        ("vue", "Clique sur Rejoindre", "clicked=rejoindre"),
        ("vue", "Va dans le salon vacances", "clicked=vacances"),
        ("vue", "Ouvre les paramètres", "clicked=reglages"),
        ("vue", "Coupe le micro", "clicked=micro"),
        ("vue", "Choisis la couleur verte", "clicked=vert"),
        ("vue", "Prends la gomme", "clicked=gomme"),
        ("vue", "Mets un pouce au message de Noa", "clicked=pouce noa"),
        ("vue", "À quelle heure est la réunion ?", "14"),
        ("vue", "Résume la conversation", "jeudi"),
        ("vue", "Réponds que je serai là", "typed=je serai là"),
    ];

    /// Says that order to the app, and gives all that it did.
    fn carry(window: Hwnd, config: Config, cloud: Option<&Cloud>, at: usize, words: &str, yes: bool) -> String {
        let (mut driving, mut listener) = begin(window, config, cloud.cloned());
        let (sound, voice) = (sound(at), cloud.cloned());
        let said = thread::spawn(move || crate::voice::say(sound, &mut listener, voice.as_ref()));
        let (mut steps, mut first, start) = (Vec::new(), None, Instant::now());
        loop {
            assert!(start.elapsed() < Duration::from_secs(40), "{words}: no end");
            match driving.try_recv() {
                Some(Event::Confirm(what)) => {
                    steps.push(format!("[asked: {what} -> {yes}]"));
                    driving.answer(yes);
                }
                Some(Event::Doing(what)) => {
                    first.get_or_insert(Instant::now());
                    steps.push(what);
                }
                Some(Event::Done(say)) => break steps.push(format!("done {say}")),
                Some(Event::Failed(why)) => break steps.push(format!("FAILED {why}")),
                None => thread::sleep(Duration::from_millis(5)),
            }
        }
        let (whole, said) = (Instant::now(), said.join().unwrap());
        let after = |then: Instant| then.saturating_duration_since(said).as_millis();
        thread::sleep(Duration::from_millis(400));
        let (first, steps) = (first.map_or(0, after), steps.join(" | "));
        println!("{words}\n    first {first} ms, whole {} ms: {steps}", after(whole));
        steps
    }

    /// What is found in the picture of a page that describes nothing, and how long that
    /// takes there and in the windows that are open now. Of these, only numbers are shown.
    #[test]
    #[ignore = "needs the windows of scripts/order-bench.ps1"]
    fn finds_what_is_only_drawn_for_real() {
        let _turn = context::one_at_a_time();
        let eyes = Eyes::open().unwrap();
        let look = |window: Hwnd| {
            let start = Instant::now();
            let mut scene = eyes.look(window, &Config::default().context_exclude).unwrap();
            let (named, looked) = (scene.controls.len(), start.elapsed().as_millis());
            scene.see();
            let seen = start.elapsed().as_millis() - looked;
            let count = |kind: &str| scene.controls.iter().filter(|control| control.kind == kind).count();
            let (texts, drawings) = (count(TEXT), count(DRAWING));
            println!("{named:>4} named in {looked:>3} ms");
            println!("     then {texts:>3} texts and {drawings:>2} drawings in {seen:>3} ms");
            scene
        };
        println!("\nthe page:");
        let scene = look(window_of("vue"));
        let start = Instant::now();
        let board = scene.board().expect("a board");
        println!("its board: {} bytes in {} ms", board.len(), start.elapsed().as_millis());
        std::fs::write("target/orders/board.png", board).unwrap();
        let texts: Vec<_> = scene.controls.iter().filter(|c| c.kind == TEXT).map(|c| c.name.as_str()).collect();
        println!("{}", texts.join(" | "));
        println!("the windows that are open:");
        hands::open_windows().iter().filter(|open| open.window.is_shown()).for_each(|open| drop(look(open.window)));
        for wanted in ["général", "vacances", "Rejoindre", "Envoyer", "Écrire un message"] {
            assert!(texts.iter().any(|text| plain(text).contains(&plain(wanted))), "{wanted}");
        }
        assert!(scene.controls.iter().filter(|c| c.kind == DRAWING).count() >= 12);
    }

    /// The first of `SIGHTS`, understood and clicked with nothing leaving this PC.
    #[test]
    #[ignore = "acts on the windows of scripts/order-bench.ps1"]
    fn clicks_what_is_only_drawn_for_real() {
        let _turn = context::one_at_a_time();
        let page = window_of("vue");
        let (_, words, wanted) = SIGHTS[0];
        let config = Config { control: "reflex".into(), ..Config::default() };
        carry(page, config, None, BENCH.len() + ACTS.len(), words, false);
        assert!(hands::title(page).contains(wanted), "{}", hands::title(page));
    }

    /// All of `SIGHTS`, with the real provider. It takes the mouse for about 30 seconds.
    #[test]
    #[ignore = "acts on the windows of scripts/order-bench.ps1, and needs an API key"]
    fn sees_for_real() {
        let _turn = context::one_at_a_time();
        let (cloud, page) = (Cloud::pick(""), window_of("vue"));
        let config = || Config { control_sees: true, ..turned_on() };
        let mut right = 0;
        for (at, (_, words, wanted)) in SIGHTS.iter().enumerate() {
            let steps = carry(page, config(), cloud.as_ref(), BENCH.len() + ACTS.len() + at, words, true);
            let all = format!("{} {steps}", hands::title(page)).to_lowercase();
            right += usize::from(all.contains(wanted));
            println!("    {} {wanted}", if all.contains(wanted) { "+" } else { "-" });
        }
        println!("right: {right}/{}", SIGHTS.len());
        assert!(right + 1 >= SIGHTS.len());
    }

    fn window_of(app: &str) -> Hwnd {
        let (class, title) = match app {
            "explorer" => ("CabinetWClass", "Notchvox-essai"),
            "chrome" => ("Chrome_WidgetWin_1", "Notchvox-essai"),
            "vue" => ("Chrome_WidgetWin_1", "Notchvox-vue"),
            _ => ("Chrome_WidgetWin_1", app),
        };
        hands::find(class, title).unwrap_or_else(|| panic!("{app}: its window is not open"))
    }

    fn sound(at: usize) -> Vec<i16> {
        let wav = std::fs::read(format!("target/orders/{at:02}.wav")).expect("made by the bench script");
        let data = wav.windows(4).position(|w| w == b"data").unwrap() + 8;
        wav[data..].chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect()
    }

    /// Says 20 orders at the pace of speech, two at a time, to the real provider, and
    /// carries none out. The times are those of the app, from the last word to the moment
    /// the first act would start. The sounds and the two windows come from
    /// `scripts/order-bench.ps1`, which runs this. With `NOTCHVOX_LOCAL`, nothing leaves
    /// this PC, and only the orders it understands alone can be right.
    #[test]
    #[ignore = "needs the windows of scripts/order-bench.ps1 and an API key"]
    fn orders_for_real() {
        let _turn = context::one_at_a_time();
        let cloud = std::env::var_os("NOTCHVOX_LOCAL").is_none().then(|| Cloud::pick("").expect("an API key"));
        let cloud = cloud.as_ref();
        hands::find_apps();
        let next = std::sync::Mutex::new(0..BENCH.len());
        let results = std::sync::Mutex::new(Vec::new());
        let one = |at: usize| {
            let (app, said, wanted) = BENCH[at];
            let (config, apps) = (turned_on(), hands::apps());
            let eyes = Eyes::open().unwrap_or_else(|err| panic!("{app}: {err:#}"));
            // Its names are the user's own: they stay here.
            let ours = app != "Orca";
            let ((known, to_know), (to, heard)) = (channel(), channel());
            let live = cloud.and_then(Cloud::line).filter(|_| ours).map(|line| listen(line, false));
            let mut listener = Listener::new(to_know, Ear::open("fr"), live, to);
            let window = window_of(app);
            thread::scope(|scope| {
                let last = scope.spawn(move || {
                    crate::voice::say(sound(at), &mut listener, cloud)
                });
                let start = Instant::now();
                let mut scene = eyes.look(window, &config.context_exclude).unwrap();
                let (mut seeing, windows) = (scene.seeing(), hands::open_windows());
                let told = std::sync::Mutex::new(Vec::new());
                let heard = order_in(&mut scene, &mut seeing, &heard, |scene| {
                    let sentences = sentences(&World::of(scene, &windows, &apps, false), "fr");
                    let _ = known.send(Known { sentences, screen: ours.then(|| shown(scene, &windows, &[], false)) });
                    told.lock().unwrap().push(start.elapsed().as_millis().to_string());
                });
                let (heard, look) = (heard.expect("an order"), told.into_inner().unwrap().join(" then "));
                let world = World::of(&scene, &windows, &apps, false);
                let by_reflex = heard.words.as_deref().and_then(|words| reflex(words, &world));
                let way = match (&by_reflex, &heard.plan) {
                    (Some(_), _) => "here",
                    (_, Some(_)) => "live",
                    _ => "words",
                };
                let mut said_back = String::new();
                let acts = match (by_reflex, &heard.plan) {
                    (Some(act), _) => Ok(vec![act]),
                    (None, Some(plan)) => read(plan, &world).with_context(|| plan.clone()).map(|plan| {
                        said_back = plan.say;
                        plan.acts
                    }),
                    (None, None) => Err(anyhow::anyhow!("left to a model that reads: {:?}", heard.words)),
                };
                let done = Instant::now();
                let first = done.duration_since(last.join().unwrap()).as_millis();
                let shown = match &acts {
                    Ok(acts) if acts.is_empty() => format!("nothing: {said_back}"),
                    Ok(acts) => acts.iter().map(|act| short(act, &scene)).collect::<Vec<_>>().join(", "),
                    Err(err) => format!("{err:#}"),
                };
                let good = wanted.split('|').any(|wanted| shown.to_lowercase().starts_with(&wanted.to_lowercase()));
                let line = format!(
                    "{} {app:<9} {:>4} told in {look:>12} ms {first:>6} ms  {way:<6} {said} -> {shown}",
                    if good { "+" } else { "-" },
                    scene.controls.len()
                );
                results.lock().unwrap().push((at, first, good, way, line));
            });
        };
        thread::scope(|scope| {
            for _ in 0..2 {
                scope.spawn(|| {
                    while let Some(at) = { next.lock().unwrap().next() } {
                        one(at);
                    }
                });
            }
        });
        let mut results = results.into_inner().unwrap();
        results.sort_by_key(|result| result.0);
        println!();
        results.iter().for_each(|(.., line)| println!("{line}"));
        for way in ["here", "live", "words", ""] {
            let mut firsts: Vec<_> = results.iter().filter(|r| way.is_empty() || r.3 == way).map(|r| r.1).collect();
            firsts.sort_unstable();
            if let (Some(slowest), median) = (firsts.last(), firsts.get(firsts.len() / 2)) {
                let way = if way.is_empty() { "all" } else { way };
                println!("{way}: {} orders, first act: median {} ms, slowest {slowest} ms", firsts.len(), median.unwrap());
            }
        }
        println!("right: {}/{}", results.iter().filter(|r| r.2).count(), results.len());
    }

    /// Carries orders out, in those two windows only, and looks at what became of them. It
    /// takes the keyboard for about 20 seconds, and stops if the mouse moves.
    #[test]
    #[ignore = "acts on the windows of scripts/order-bench.ps1, and needs an API key"]
    fn acts_for_real() {
        let _turn = context::one_at_a_time();
        let cloud = Cloud::pick("");
        hands::find_apps();
        let mut orders = ACTS.iter().enumerate();
        let mut run = |window: Hwnd| {
            let (at, (_, words, yes)) = orders.next().unwrap();
            carry(window, turned_on(), cloud.as_ref(), BENCH.len() + at, words, *yes == "yes");
        };
        let mut wrong = Vec::new();
        let mut check = |what: &str, good: bool| {
            println!("    {} {what}", if good { "+" } else { "-" });
            if !good {
                wrong.push(what.to_string());
            }
        };
        let folder = window_of("explorer");
        run(folder);
        check("the folder opened", hands::title(folder).starts_with("Photos"));
        run(folder);
        check("and closed", hands::title(folder).starts_with("Notchvox-essai"));
        run(folder);
        check("a folder was made", std::path::Path::new("target/orders/Notchvox-essai/Vacances").is_dir());
        let page = window_of("chrome");
        run(page);
        // A title may well begin with a capital.
        let title = hands::title(page).to_lowercase();
        check(&format!("two fields were filled: {title}"), title.contains("réunion de lundi") && title.contains("haute"));
        run(page);
        check("the text is in its field", hands::title(page).to_lowercase().contains("message=bonjour à tous"));
        run(page);
        check("a no sends nothing", !hands::title(page).contains("sent"));
        run(page);
        check("a yes sends", hands::title(page).contains("sent"));
        assert!(wrong.is_empty(), "{wrong:?}");
    }

    fn short(act: &Act, scene: &Scene) -> String {
        let name = |at: &usize| scene.controls[*at].name.clone();
        match act {
            Act::Click(at) => format!("click {}", name(at)),
            Act::Select(at) => format!("select {}", name(at)),
            Act::Write { into, text } => {
                format!("write {text:?} in {}", into.as_ref().map_or("place".into(), name))
            }
            Act::Press(keys) => format!("press {keys}"),
            Act::Scroll { down } => format!("scroll {}", if *down { "down" } else { "up" }),
            Act::Launch(app) => format!("open {}", app.name),
            Act::Show(_, app) => format!("open {app} (its window)"),
            Act::Search(text) => format!("search {text}"),
            Act::Touch(at, name) => format!("touch {at} {name}"),
            Act::Look => "look".into(),
        }
    }
}
