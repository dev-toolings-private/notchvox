//! The floating island: a small pill at the bottom of the screen that grows
//! into a voice bar while listening and into a card when the agent answers.

use std::cell::Cell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::{Duration, Instant};

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::agent::{self, ASSISTANTS, Asking, Conversation, Failure, Reply, SignInRequired, State};
use crate::answer;
use crate::audio::{self, Kind, Meter, Microphone};
use crate::cloud::{Cloud, PROVIDERS};
use crate::config::{self, Config};
use crate::glass::Glass;
use crate::history::{self, Exchange};
use crate::i18n;
use crate::journal;
use crate::keys;
use crate::mouse::{self, Mouse};
use crate::orca::{self, Agent};
use crate::paste;
use crate::speech::{self, Speech};
use crate::t;
use crate::tray::{Tray, Wish};
use crate::voice::{self, Mode, Voice};
use crate::win::Hwnd;
use crate::window::{self, Control, Page};

/// Smoked glass: dark, slightly blue tints over the blurred desktop, light
/// veils for what is raised on it, and a single accent.
pub mod color {
    /// Opaque, for text on light buttons and for messages.
    pub const BACKGROUND: u32 = 0x1a1920;
    /// Tints over the glass (RGBA): the panel, lighter towards its top, and
    /// the small capsule and bars.
    pub const PANEL_TOP: u32 = 0x2a2831c4;
    pub const PANEL: u32 = 0x18171ee0;
    pub const PILL: u32 = 0x18171ecc;
    /// The same without glass.
    pub const PANEL_SOLID: u32 = 0x1a1920fa;
    /// Hairline that catches the light around glass surfaces (RGBA).
    pub const EDGE: u32 = 0xffffff26;
    /// Composer and cards (RGBA).
    pub const RAISED: u32 = 0x2a2c39b3;
    /// Chips, hover (RGBA).
    pub const SECONDARY: u32 = 0xffffff17;
    /// Question bubbles (RGBA).
    pub const BUBBLE: u32 = 0xffffff24;
    /// Command blocks (RGBA).
    pub const WELL: u32 = 0x0000004d;
    pub const BORDER: u32 = 0xffffff1a;
    pub const MUTED_FG: u32 = 0xa6a6b0;
    pub const FOREGROUND: u32 = 0xe9e9ef;
    pub const ACCENT: u32 = 0x169ad8;
    pub const WARNING: u32 = 0xe9b35f;
    pub const DESTRUCTIVE: u32 = 0xef4444;
}

const UI_FONT: &str = "Segoe UI Variable Text";
pub const CODE_FONT: &str = "Cascadia Mono";

/// Answer panel width and tallest height; past it the conversation scrolls.
const PANEL_W: f32 = 500.0;
const PANEL_MAX_H: f32 = 540.0;
const PANEL_RADIUS: f32 = 20.0;

const BAR_COUNT: usize = 24;

/// ~1.5 s: the mouse is often outside the capsule when a wider bar closes.
const LINGER_TICKS: u8 = 45;

/// Idle capsule, resting and expanded (logical pixels), and its timings.
const REST_W: f32 = 72.0;
const REST_H: f32 = 26.0;
const PILL_W: f32 = 400.0;
/// One line of a list, and the title above it.
const ROW_H: f32 = 32.0;
const TITLE_H: f32 = 28.0;
/// The menu the bar grows into: its lines, and the sentence under a list.
const MENU_ROW_H: f32 = 36.0;
const MENU_SAYS_H: f32 = 64.0;
const MENU_PAD: f32 = 6.0;
/// Microphones shown besides « Automatique ».
const MAX_MICROPHONES: usize = 4;
/// Agents of Orca in the menu: what fits in the window.
const MAX_AGENTS: usize = 9;
/// The settings have columns 0 and 1; models, efforts and assistants come next.
const MODEL_COLUMN: usize = 2;
const ASSISTANT_COLUMN: usize = 4;
/// Lines of models shown at once: OpenCode may offer dozens. The half line tells
/// that there is more below.
const MODEL_ROWS: f32 = 5.5;
/// In `config.toml`, the choice of our own server.
const SERVER: &str = "serveur";
const PILL_H: f32 = 44.0;

fn lerp(from: f32, to: f32, t: f32) -> f32 {
    from + (to - from) * t
}

/// Progress of `p` through the window `from..to`, clamped to 0..1: lets
/// each part of the capsule move during its own slice of the transition.
fn slice(p: f32, from: f32, to: f32) -> f32 {
    ((p - from) / (to - from)).clamp(0.0, 1.0)
}

/// A damped spring from `from` to `to`, starting with velocity `velocity`
/// (progress units per second). Slightly under-damped: it settles with a
/// barely visible overshoot, which reads as physical rather than mechanical.
#[derive(Clone, Copy)]
struct HoverMotion {
    start: Instant,
    from: f32,
    to: f32,
    velocity: f32,
}

impl HoverMotion {
    /// Natural frequency (rad/s) and damping ratio.
    const OMEGA: f32 = 2.0 * std::f32::consts::PI / 0.42;
    const ZETA: f32 = 0.82;

    fn at(&self, t: f32) -> f32 {
        let (w0, z) = (Self::OMEGA, Self::ZETA);
        let wd = w0 * (1.0 - z * z).sqrt();
        let d0 = self.from - self.to;
        let decay = (-z * w0 * t).exp();
        self.to + decay * (d0 * (wd * t).cos() + (self.velocity + z * w0 * d0) / wd * (wd * t).sin())
    }

    fn elapsed(&self) -> f32 {
        self.start.elapsed().as_secs_f32()
    }

    fn progress(&self) -> f32 {
        self.at(self.elapsed())
    }

    fn velocity_now(&self) -> f32 {
        let t = self.elapsed();
        (self.at(t + 0.001) - self.at(t)) / 0.001
    }

    fn done(&self) -> bool {
        let t = self.elapsed();
        t > 1.5 || ((self.at(t) - self.to).abs() < 0.002 && self.velocity_now().abs() < 0.02)
    }
}

// Lucide icons bundled by gpui-kit-assets.
const ICON_MIC: &str = "icons/mic.svg";
const ICON_ASK: &str = "icons/message-circle.svg";
const ICON_BACK: &str = "icons/chevron-left.svg";
const ICON_MORE: &str = "icons/chevron-right.svg";
const ICON_SETTINGS: &str = "icons/settings-2.svg";
const ICON_EDIT: &str = "icons/pencil.svg";
const ICON_SHOW: &str = "icons/eye.svg";
const ICON_HIDE: &str = "icons/eye-off.svg";
const ICON_OPEN: &str = "icons/chevron-down.svg";
pub const ICON_X: &str = "icons/x.svg";
const ICON_STOP: &str = "icons/square.svg";
pub const ICON_GLOBE: &str = "icons/globe.svg";
pub const ICON_SEND: &str = "icons/arrow-up.svg";
pub const ICON_ALERT: &str = "icons/circle-alert.svg";
const ICON_WINDOW: &str = "icons/app-window.svg";
pub const ICON_FAST: &str = "icons/zap.svg";
pub const ICON_COPY: &str = "icons/copy.svg";
pub const ICON_PASTE: &str = "icons/corner-down-left.svg";

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Idle,
    Listening,
    Thinking,
    Typing,
}

/// What the menu shows: what is in use now, or the choices for one of them.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Menu {
    Home,
    Target,
    Microphone,
    Voice,
    Answers,
}

/// The parts of the open bar. The middle one tells about the one under the mouse.
#[derive(Clone, Copy, PartialEq)]
enum Part {
    Ask,
    Dictate,
    Settings,
}

/// The settings that change often. The others are in the ordinary window.
pub struct Settings {
    menu: Menu,
    pub microphones: Vec<Microphone>,
    /// Which of `PROVIDERS` have a key.
    pub keys: [bool; PROVIDERS.len()],
    /// Column and line under the mouse: the sentence is about it.
    pub pointed: Option<(usize, usize)>,
    /// The key of this provider is being typed, in place of the sentence.
    pub entering: Option<usize>,
    /// It can be read while it is typed.
    pub key_shown: bool,
    /// What became of the last key, until the mouse points at something.
    pub message: Option<String>,
}

impl Settings {
    /// Slow enough to stay off the UI thread.
    pub fn read() -> Self {
        let has_key = |at: usize| keys::get(PROVIDERS[at].id, PROVIDERS[at].variable).is_some();
        Self::new(audio::microphones(), std::array::from_fn(has_key))
    }

    pub fn new(microphones: Vec<Microphone>, keys: [bool; PROVIDERS.len()]) -> Self {
        Self { menu: Menu::Home, microphones, keys, pointed: None, entering: None, key_shown: false, message: None }
    }
}

/// One line of the settings.
pub struct Choice {
    pub title: String,
    /// What choosing it does.
    pub says: String,
    pub picked: bool,
    /// Not picked by name, but « Automatique » settled on it.
    pub in_use: bool,
    /// Cannot work as it is.
    pub dim: bool,
    pub aside: Aside,
    pub action: Action,
}

pub enum Aside {
    Nothing,
    Text(&'static str),
    /// Where an agent works.
    Project(String),
    /// A button to change the key of this provider.
    EditKey(usize),
}

#[derive(Clone)]
pub enum Action {
    /// An empty name lets Murmure choose.
    Microphone(String),
    Provider(usize),
    EnterKey(usize),
    Server,
    /// Who answers the questions, of `ASSISTANTS`. `None` lets Murmure choose.
    Assistant(Option<usize>),
    /// Names of a model and of an effort of that assistant.
    Model(String),
    Effort(&'static str),
    /// Of `agent::SPEEDS`. Empty for the usual one.
    Speed(&'static str),
    /// Of the app. Empty for the one of Windows.
    Language(&'static str),
    /// The button that dictates. Empty for none.
    MouseButton(&'static str),
    /// Where dictations go. `None` for the focused app.
    Target(Option<Agent>),
    /// What sends them: see `Config::send`.
    Send(&'static str),
    /// Seconds the microphone stays open. `None`: always.
    MicStays(Option<u64>),
}

/// A short message above the idle capsule, with an optional button. It leaves
/// on its own once there was time to read it.
#[derive(Clone)]
struct Notice {
    since: Instant,
    text: String,
    action: Option<NoticeAction>,
}

#[derive(Clone)]
enum NoticeAction {
    /// A label, and the page of Windows it opens.
    Open(&'static str, &'static str),
    /// Sends what was just written, there or in the focused app.
    Send(Option<Agent>),
}

impl Notice {
    fn text(text: impl Into<String>) -> Self {
        Self { since: Instant::now(), text: text.into(), action: None }
    }

    /// Time left on screen. Longer texts, and buttons, get more.
    fn left(&self) -> Duration {
        let reading = Duration::from_millis(3_000 + 60 * self.text.chars().count() as u64);
        let acting = Duration::from_secs(if self.action.is_some() { 6 } else { 0 });
        (reading + acting).saturating_sub(self.since.elapsed())
    }

    /// 1 while shown, down to 0 over its last moments.
    fn opacity(&self) -> f32 {
        (self.left().as_secs_f32() / NOTICE_FADE.as_secs_f32()).min(1.0)
    }
}

const NOTICE_FADE: Duration = Duration::from_millis(250);

/// The end of `text`: what was just said matters more than how it began.
fn tail(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max {
        return text.to_string();
    }
    let end: String = text.chars().skip(count - max).collect();
    // Start on a whole word when there is one.
    format!("…{}", end.split_once(' ').map_or(end.as_str(), |(_, rest)| rest))
}

/// « Casque (AirPods Pro de kevin - Find My) » is « AirPods Pro de kevin ».
fn short_name(name: &str) -> String {
    let inner = name.split_once('(').and_then(|(_, rest)| rest.trim_end().strip_suffix(')')).unwrap_or(name);
    // Windows numbers a device plugged into another port: « 2- Wave Go ».
    let inner = inner.split_once("- ").filter(|(n, _)| n.parse::<u8>().is_ok()).map_or(inner, |(_, rest)| rest);
    inner.trim_end_matches(" - Find My").trim().to_string()
}

fn audio_is_missing(settings: &Settings) -> bool {
    settings.microphones.is_empty()
}

fn no_microphone() -> Notice {
    Notice {
        since: Instant::now(),
        text: t!("microphone.none").into(),
        action: Some(NoticeAction::Open(t!("microphone.sound_settings"), "ms-settings:sound")),
    }
}

/// The OS window never changes size (resizing makes Windows stretch the last
/// frame for a moment). Only its clickable region follows the visible shape,
/// so clicks around the island reach the windows behind it.
const WINDOW_SIZE: (f32, f32) = (520.0, 560.0);

struct Turn {
    question: String,
    reply: Result<Reply, Failure>,
}

/// What became of a recording made for the window.
pub enum Said {
    /// The words, what they sounded like, and what went wrong on the way.
    Question(String, Vec<u8>, Option<&'static str>),
    Problem(String),
}

/// The recording made for the window, while it lasts.
pub struct Ears {
    /// The user can speak.
    pub live: bool,
    pub level: f32,
    /// Text heard so far.
    pub heard: String,
    /// The user is done; the words are on their way, from this provider.
    pub transcribing: Option<Option<&'static str>>,
}

type Shortcut = (Modifiers, Code, &'static [&'static str]);

/// A shortcut released sooner than this was tapped, not held.
const TAP: Duration = Duration::from_millis(400);

pub struct Island {
    phase: Phase,
    hovered: bool,
    /// Live transcript while listening.
    heard: String,
    /// Question being answered.
    pending: Option<String>,
    turns: Vec<Turn>,
    notice: Option<Notice>,
    /// The settings, while they are open.
    settings: Option<Settings>,
    /// The part of the bar under the mouse.
    over: Option<Part>,
    /// The app the user was last in.
    behind: Option<Hwnd>,
    /// The last one where one can write, and its name.
    writes_in: Option<(Hwnd, String)>,
    mouse: Mouse,
    /// The agent of Orca that gets the dictations. `None` for the focused app.
    /// Not kept: terminals close.
    target: Option<Agent>,
    /// The language changed: the fields keep their old hint until the next tick.
    untranslated: bool,
    /// Shows a state without the microphone nor the network, for a screenshot.
    demo: bool,
    /// The icon by the clock.
    tray: Option<Tray>,
    /// The models and efforts are shown above the composer; the line under the mouse.
    models: Option<Option<(usize, usize)>>,
    /// The ordinary window, while it is open.
    control: Option<(AnyWindowHandle, WeakEntity<Control>)>,
    /// The recording is for the window, which shows it in place of the bar.
    to_window: bool,
    said: Option<Said>,
    /// The sound of the question, for its trace.
    spoken: Vec<f32>,
    /// Masked, and apart from the question: a key must never be sent as one.
    key_input: Entity<InputState>,
    levels: VecDeque<f32>,
    conversation: Conversation,
    /// Its name in `history`.
    talk: String,
    /// Bumped when the user closes the panel, so late answers are dropped.
    generation: u64,
    /// When the pending question was asked.
    asked_at: Instant,
    /// The sign-in command was just copied.
    copied: bool,
    /// Height the answer panel took at its last layout.
    panel_h: Rc<Cell<f32>>,
    scroll: ScrollHandle,
    input: Entity<InputState>,
    focus: FocusHandle,
    meter: Meter,
    /// Windows' own recognizer, for questions when our server is away.
    speech: Speech,
    voice: Voice,
    /// What the voice server is listening for; `None` when Windows listens.
    mode: Option<Mode>,
    /// State to come back to after a dictation.
    resume: Phase,
    /// When the shortcut that started the recording went down.
    pressed: Option<Instant>,
    /// Started with a short press: the next press ends it.
    hwnd: Option<Hwnd>,
    /// `None` where Windows cannot provide it: surfaces are solid then.
    glass: Option<Rc<Glass>>,
    /// Size last given to the OS window; `None` until the first placement.
    placed: Option<((f32, f32), f32)>,
    /// Frames left to force-redraw after a resize.
    refresh_frames: u8,
    /// Ticks the mouse has spent outside the expanded capsule.
    leave_ticks: u8,
    /// Ticks the capsule still stays open without the mouse, after a bar closed.
    linger_ticks: u8,
    /// Expand / fold of the idle capsule in progress, if any.
    motion: Option<HoverMotion>,
    /// Animation clock, in ticks.
    frame: u32,
    dictate: Option<(HotKey, &'static [&'static str])>,
    ask: Option<(HotKey, &'static [&'static str])>,
    _hotkeys: Option<GlobalHotKeyManager>,
}

impl Island {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(t!("bar.question_hint")));
        cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { .. } => this.submit(window, cx),
            // The round button turns from "speak" into "send".
            InputEvent::Change => cx.notify(),
            _ => {}
        })
        .detach();

        // The first free shortcut wins: another program may already own one.
        let key_input = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder(t!("key.paste")));
        cx.subscribe_in(&key_input, window, |this, _, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.submit_key(window, cx);
            }
        })
        .detach();

        let dictate: [Shortcut; 3] = [
            (Modifiers::CONTROL | Modifiers::SHIFT, Code::Space, &["Ctrl", "Maj", "Espace"]),
            (Modifiers::CONTROL | Modifiers::ALT, Code::Space, &["Ctrl", "Alt", "Espace"]),
            (Modifiers::CONTROL | Modifiers::SHIFT, Code::F9, &["Ctrl", "Maj", "F9"]),
        ];
        let ask: [Shortcut; 2] = [
            (Modifiers::CONTROL | Modifiers::ALT, Code::KeyM, &["Ctrl", "Alt", "M"]),
            (Modifiers::CONTROL | Modifiers::SHIFT, Code::F10, &["Ctrl", "Maj", "F10"]),
        ];
        let hotkeys = GlobalHotKeyManager::new().map_err(|err| journal::note(format!("raccourcis: {err}"))).ok();
        let first_free = |candidates: &[Shortcut]| {
            let manager = hotkeys.as_ref()?;
            candidates.iter().find_map(|(mods, code, label)| {
                let hotkey = HotKey::new(Some(*mods), *code);
                manager.register(hotkey).is_ok().then_some((hotkey, *label))
            })
        };
        let (dictate, ask) = (first_free(&dictate), first_free(&ask));
        if dictate.is_none() {
            journal::note("aucun raccourci libre pour dicter");
        }

        let tooltip =
            dictate.map_or("Murmure".to_string(), |(_, keys)| format!("Murmure : {} pour dicter", keys.join(" + ")));
        let tray = Tray::new(&tooltip).map_err(|err| journal::note(t!("tray.unavailable", error = err))).ok();

        let hwnd = Hwnd::from_window(window);
        if let Some(h) = hwnd {
            h.make_tool_window();
        }
        let glass = hwnd.and_then(|h| {
            Glass::new(h.hwnd())
                .map_err(|err| journal::note(format!("effet verre indisponible: {err}")))
                .ok()
                .map(Rc::new)
        });

        // ~30 fps pump: hotkey, speech events, mic level, window size.
        let own = window.window_handle();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(33)).await;
                // Only the end of the island stops this: the shortcuts depend on it.
                if this.upgrade().is_none() {
                    break;
                }
                let _ = Self::in_own_window(&this, own, cx, |island, window, cx| island.tick(window, cx));
            }
        })
        .detach();

        let (config, problem) = Config::load();
        i18n::choose(&config.interface);
        let language = std::env::var("MURMURE_LANG").unwrap_or_else(|_| "fr-FR".into());
        let mut island = Self {
            phase: Phase::Idle,
            hovered: false,
            heard: String::new(),
            pending: None,
            turns: Vec::new(),
            notice: problem.map(Notice::text),
            settings: None,
            over: None,
            behind: None,
            writes_in: None,
            mouse: Mouse::new(&config.mouse_button),
            target: None,
            // They were made before the settings told the language.
            untranslated: true,
            demo: false,
            tray,
            models: None,
            control: None,
            to_window: false,
            said: None,
            spoken: Vec::new(),
            key_input,
            levels: VecDeque::from(vec![0.0; BAR_COUNT]),
            conversation: Conversation::default(),
            talk: history::new_id(),
            generation: 0,
            asked_at: Instant::now(),
            copied: false,
            panel_h: Rc::new(Cell::new(PANEL_MAX_H)),
            scroll: ScrollHandle::new(),
            input,
            focus: cx.focus_handle(),
            meter: Meter::new(&config),
            speech: Speech::spawn(language),
            voice: Voice::new(config),
            mode: None,
            resume: Phase::Idle,
            pressed: None,
            hwnd,
            glass,
            placed: None,
            refresh_frames: 0,
            leave_ticks: 0,
            linger_ticks: 0,
            motion: None,
            frame: 0,
            dictate,
            ask,
            _hotkeys: hotkeys,
        };
        island.apply_demo();
        island.look_for_assistants(cx);
        if orca::installed() {
            island.look_for_agents(cx);
        }
        match std::env::var("MURMURE_DEMO").as_deref() {
            Ok("window") => island.open_window(Page::Settings, None, cx),
            Ok(demo) if demo.starts_with("talk") => {
                let talk = window::demo_talks(demo);
                if demo == "talk-voice" {
                    (island.to_window, island.phase) = (true, Phase::Listening);
                }
                island.open_window(Page::Talk, talk, cx);
            }
            Ok("diagnostic") => {
                journal::finished(journal::Dictation {
                    at: journal::now(),
                    by: "OpenAI".into(),
                    app: "orca.exe".into(),
                    opening: Duration::from_millis(1_130),
                    sound: Duration::from_millis(5_400),
                    transcription: Duration::from_millis(920),
                    cleanup: Duration::from_millis(640),
                    paste: Duration::from_millis(60),
                    heard: "Euh, on se voit jeudi, non attends, vendredi à dix heures.".into(),
                    written: "On se voit vendredi à 10 h.".into(),
                    ..Default::default()
                });
                island.open_window(Page::Diagnostic, None, cx);
            }
            _ => {}
        }
        if std::env::var_os("MURMURE_DEBUG").is_some() {
            journal::keep_sound(true);
            island.open_window(Page::Diagnostic, None, cx);
        }
        island
    }

    /// `MURMURE_DEMO=hover|menu|listening|transcribing|thinking|silence|settings|chat-settings|models|key|panel|window|diagnostic` opens the island in that
    /// state with sample content, to check the design without speaking.
    fn apply_demo(&mut self) {
        let Ok(demo) = std::env::var("MURMURE_DEMO") else { return };
        self.demo = true;
        history::stay_in_memory();
        match demo.as_str() {
            "hover" | "hover-ask" | "hover-dictate" | "hover-settings" => {
                self.hovered = true;
                self.linger_ticks = u8::MAX;
                self.over = match demo.as_str() {
                    "hover-ask" => Some(Part::Ask),
                    "hover-dictate" => Some(Part::Dictate),
                    "hover-settings" => Some(Part::Settings),
                    _ => None,
                };
            }
            "menu" | "menu-voice" | "menu-micro" | "menu-answers" | "menu-target" => {
                let mut settings = Settings::read();
                settings.menu = match demo.as_str() {
                    "menu-voice" => Menu::Voice,
                    "menu-micro" => Menu::Microphone,
                    "menu-answers" => Menu::Answers,
                    "menu-target" => Menu::Target,
                    _ => Menu::Home,
                };
                self.settings = Some(settings);
                self.hovered = true;
                self.linger_ticks = u8::MAX;
            }
            "written" | "written-to" => {
                let to = (demo == "written-to").then(|| orca::found().into_iter().next()).flatten();
                let text = match &to {
                    Some(agent) => t!("send.written_to", name = agent.label()),
                    None => t!("send.written").into(),
                };
                self.notice = Some(Notice { since: Instant::now(), text, action: Some(NoticeAction::Send(to)) });
            }
            "notice" => {
                self.notice = Some(Notice {
                    since: Instant::now(),
                    text: "Windows bloque la dictée tant que « Reconnaissance vocale en ligne » est désactivée. \
                           Active-la, puis réessaie. En attendant, tu peux taper ta question."
                        .into(),
                    action: Some(NoticeAction::Open("Ouvrir les paramètres", "ms-settings:privacy-speech")),
                });
            }
            "listening" => {
                self.phase = Phase::Listening;
                self.heard = "Quel temps fera-t-il demain à Lyon".into();
                self.levels = (0..BAR_COUNT).map(|i| (i as f32 * 0.7).sin().abs() * 0.8).collect();
            }
            "transcribing" => {
                self.phase = Phase::Thinking;
                self.heard = "Quel temps fera-t-il demain à Lyon et est-ce qu'il faut un manteau".into();
            }
            "settings" | "chat-settings" => {
                let microphone = |name: &str, kind, default| Microphone { name: name.into(), kind, default };
                self.settings = Some(Settings::new(
                    vec![
                        microphone("Casque (AirPods Pro de kevin - Find My)", Kind::Wireless, true),
                        microphone("Microphone (Elgato Wave Go)", Kind::Usb, false),
                    ],
                    [false, false, true],
                ));
                // No mouse to keep it open.
                self.hovered = true;
                self.linger_ticks = u8::MAX;
                if demo == "chat-settings" {
                    self.turns.push(Turn {
                        question: "Hello".into(),
                        reply: Ok(Reply { text: "Hello ! Que puis-je faire pour toi ?".into(), sources: vec![] }),
                    });
                    self.notice = Some(no_microphone());
                }
            }
            "models" => {
                self.models = Some(None);
                self.turns.push(Turn {
                    question: "Hello, comment ça va ?".into(),
                    reply: Ok(Reply { text: "Salut ! Ça va très bien, merci, et toi ?".into(), sources: vec![] }),
                });
            }
            "key" => {
                self.settings = Some(Settings::new(vec![], [false; PROVIDERS.len()]));
                if let Some(settings) = &mut self.settings {
                    settings.entering = Some(0);
                }
            }
            "silence" => self.notice = Some(Notice::text("Je n'ai rien entendu.")),
            "thinking" => {
                self.phase = Phase::Thinking;
                self.pending = Some("Quel temps fera-t-il demain à Lyon ?".into());
            }
            "error" => self.turns.push(Turn {
                question: "hello".into(),
                reply: Err(anyhow::Error::new(SignInRequired {
                    title: "Connexion requise",
                    help: "Claude Code n'est pas connecté sur ce PC. Lance cette commande dans un terminal, \
                           connecte-toi, puis réessaie."
                        .into(),
                    command: "claude auth login",
                })
                .into()),
            }),
            "chat" => {
                for n in 1..=3 {
                    self.turns.push(Turn {
                        question: format!("Question {n} : comment renommer une branche Git déjà poussée sur le serveur ?"),
                        reply: Ok(Reply {
                            text: "Renomme-la en local avec `git branch -m nouveau-nom`, puis pousse-la avec \
                                   `git push -u origin nouveau-nom`.\n\nSupprime ensuite l'ancienne sur le serveur \
                                   avec `git push origin --delete ancien-nom`. Préviens les autres : ils devront \
                                   récupérer la nouvelle branche."
                                .into(),
                            sources: vec![],
                        }),
                    });
                }
                self.phase = Phase::Thinking;
                self.pending = Some("Et si quelqu'un a déjà travaillé dessus ?".into());
                self.scroll.scroll_to_bottom();
            }
            "panel" => self.turns.push(Turn {
                question: "Quel temps fera-t-il demain à Lyon ?".into(),
                reply: Ok(Reply {
                    text: "Demain à Lyon, temps sec et ensoleillé le matin, quelques nuages l'après-midi. Entre 2 °C au lever du jour et 9 °C l'après-midi, vent faible du nord.".into(),
                    sources: vec![
                        crate::agent::Source { title: "Prévisions météo Lyon".into(), url: "https://example.com/meteo".into() },
                        crate::agent::Source { title: "Bulletin régional".into(), url: "https://example.com/bulletin".into() },
                    ],
                }),
            }),
            _ => {}
        }
    }

    /// GPUI remembers one window per entity, the last that drew it: the ordinary
    /// window draws the island's state too, and takes that place until it closes.
    /// So the island always names its own.
    fn in_own_window(
        this: &WeakEntity<Self>,
        own: AnyWindowHandle,
        cx: &mut AsyncApp,
        change: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>),
    ) -> anyhow::Result<()> {
        own.update(cx, |_, window, cx| this.update(cx, |island, cx| change(island, window, cx)))?
    }

    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(front) = Hwnd::of_another_app()
            && self.behind != Some(front)
        {
            self.behind = Some(front);
            self.writes_in = front.app_name().map(|name| (front, name)).or(self.writes_in.take());
        }
        // The window was closed while it listened.
        if self.to_window && !self.demo && self.control.as_ref().is_none_or(|(_, control)| control.upgrade().is_none())
        {
            self.cancel_for_window(cx);
        }
        if std::mem::take(&mut self.untranslated) {
            self.input.update(cx, |input, cx| input.set_placeholder(t!("bar.question_hint"), window, cx));
            self.key_input.update(cx, |input, cx| input.set_placeholder(t!("key.paste"), window, cx));
            cx.notify();
        }
        while let Some(wish) = self.tray.as_ref().and_then(Tray::try_recv) {
            match wish {
                Wish::Window => self.open_window(Page::Talk, None, cx),
                Wish::Diagnostic => self.open_window(Page::Diagnostic, None, cx),
                Wish::Quit => {
                    // First: Windows would keep showing the icon of a program that is gone.
                    self.tray = None;
                    cx.quit();
                    return;
                }
            }
        }

        while let Ok(event) = GlobalHotKeyEvent::receiver().try_recv() {
            let is = |shortcut: &Option<(HotKey, _)>| shortcut.as_ref().is_some_and(|(h, _)| h.id() == event.id());
            let dictate = is(&self.dictate);
            if !dictate && !is(&self.ask) {
                continue;
            }
            match event.state() {
                HotKeyState::Pressed => self.shortcut_down(dictate, cx),
                HotKeyState::Released => self.shortcut_up(cx),
            }
        }
        while let Some(down) = self.mouse.try_recv() {
            if down {
                self.shortcut_down(true, cx);
            } else {
                // After a tap there is nothing to hold, and no key to press again.
                self.shortcut_up(cx);
                if self.phase == Phase::Listening {
                    self.voice.end_on_silence();
                }
            }
        }

        while let Some(event) = self.voice.try_recv() {
            self.on_voice(event, window, cx);
        }

        while let Some(event) = self.speech.try_recv() {
            match event {
                // Late news from Windows while our own server is at work.
                _ if self.mode.is_some() => {}
                speech::Event::Partial(text) => self.heard = text,
                // Cancelled meanwhile: what was heard must not become a question.
                speech::Event::Final(_) if self.phase != Phase::Thinking => self.heard.clear(),
                speech::Event::Final(text) => {
                    let text = if text.is_empty() { std::mem::take(&mut self.heard) } else { text };
                    self.heard.clear();
                    if text.trim().is_empty() {
                        if self.phase == Phase::Thinking && self.pending.is_none() {
                            self.phase = Phase::Idle;
                            self.complain(Notice::text(t!("speech.nothing")));
                        }
                    } else {
                        self.heard_question(text, window, cx);
                    }
                }
                speech::Event::Error(message) => {
                    self.meter.stop();
                    if self.phase == Phase::Listening {
                        self.phase = Phase::Idle;
                    }
                    self.complain(Notice::text(message));
                }
                speech::Event::PrivacyRequired => {
                    self.meter.stop();
                    if self.phase == Phase::Listening {
                        self.phase = Phase::Idle;
                    }
                    self.to_window = false;
                    self.notice = Some(Notice {
                        since: Instant::now(),
                        text: t!("speech.blocked").into(),
                        action: Some(NoticeAction::Open(t!("speech.open_settings"), "ms-settings:privacy-speech")),
                    });
                }
            }
            cx.notify();
        }

        // Windows' recognizer waits in silence for a microphone that is not there.
        if self.phase == Phase::Listening && self.mode.is_none() && self.meter.failed() {
            self.speech.send(speech::Command::Stop);
            self.end_voice();
            self.complain(no_microphone());
            cx.notify();
        }
        if self.phase == Phase::Listening {
            self.levels.pop_front();
            self.levels.push_back(self.meter.level());
            self.spoken.push(self.meter.level());
            self.frame = self.frame.wrapping_add(1);
            cx.notify();
        }
        if self.phase == Phase::Thinking {
            self.frame = self.frame.wrapping_add(1);
            cx.notify();
        }

        self.track_hover(cx);
        self.expire_notice(cx);
        // Over the bar they leave with the mouse, but not with a half-typed key.
        let typing_key = self.settings.as_ref().is_some_and(|s| s.entering.is_some());
        if self.settings.is_some() && !self.hovered && !self.panel_open() && !typing_key {
            self.close_settings(cx);
        }

        let shape = self.window_size();
        // The region is in physical pixels: cut it again when the island is
        // dragged to a monitor with another scale.
        let placed = (shape, self.hwnd.map_or(1.0, |h| h.scale()));
        if Some(placed) != self.placed {
            let initial = self.placed.is_none();
            self.placed = Some(placed);
            // Win32 calls run on another thread: made from here, inside a GPUI
            // update, the messages they send would arrive re-entrantly.
            if let Some(h) = self.hwnd {
                std::thread::spawn(move || {
                    if initial {
                        h.place(h.anchor(true), WINDOW_SIZE.0, WINDOW_SIZE.1);
                    }
                    h.set_region(shape.0, shape.1);
                });
                if initial {
                    self.refresh_frames = 4;
                }
            }
        }
        if self.refresh_frames > 0 {
            self.refresh_frames -= 1;
            window.refresh();
            cx.notify();
        }
    }

    /// Hold the shortcut while speaking, or tap it to start and tap it again to
    /// finish. The dictation shortcut asks a question instead while the user is
    /// writing to the agent in the island.
    fn shortcut_down(&mut self, dictate: bool, cx: &mut Context<Self>) {
        match self.phase {
            Phase::Listening => self.stop_listening(cx),
            Phase::Thinking => {}
            Phase::Idle | Phase::Typing => {
                if self.window_listens(cx) {
                    self.listen_for_window(false, cx);
                    self.pressed = Some(Instant::now());
                    return;
                }
                let to_agent =
                    (self.phase == Phase::Typing || self.panel_open()) && self.hwnd.is_some_and(Hwnd::in_front);
                if dictate && !to_agent {
                    self.resume = self.phase;
                    self.start_voice(Mode::Dictation, cx);
                } else {
                    self.start_listening(cx);
                }
                self.pressed = Some(Instant::now());
            }
        }
    }

    fn shortcut_up(&mut self, cx: &mut Context<Self>) {
        let Some(pressed) = self.pressed.take() else { return };
        if self.phase != Phase::Listening {
            return;
        }
        // A tap leaves the hands free: the next one ends it.
        if pressed.elapsed() >= TAP {
            self.stop_listening(cx);
        } else if self.to_window {
            self.voice.end_on_silence();
        }
    }

    fn on_voice(&mut self, event: voice::Event, window: &mut Window, cx: &mut Context<Self>) {
        let dictation = self.mode == Some(Mode::Dictation);
        match event {
            voice::Event::Partial(text) => {
                self.heard = text;
                cx.notify();
                return;
            }
            voice::Event::Ended => {
                self.phase = Phase::Thinking;
                cx.notify();
                return;
            }
            voice::Event::Question(text) => {
                self.end_voice();
                self.heard_question(text, window, cx);
                return;
            }
            voice::Event::Written { to, sent, shell } => {
                self.end_voice();
                self.written(to, sent, shell);
            }
            voice::Event::Warning(message) => {
                self.notice = Some(Notice::text(message));
                return;
            }
            voice::Event::Nothing => {
                self.end_voice();
                if !dictation && !self.meter.failed() {
                    self.complain(Notice::text(t!("speech.nothing")));
                }
            }
            voice::Event::NoMicrophone => {
                self.end_voice();
                self.complain(no_microphone());
            }
            voice::Event::Error(message) => {
                self.end_voice();
                self.complain(Notice::text(message));
            }
        }
        // What was said before is kept; the user must know the rest is not.
        if self.meter.failed() && self.said.is_none() {
            let text = t!("microphone.unplugged_midway");
            match &mut self.notice {
                // What was written may still be sent as it is.
                Some(notice) if matches!(notice.action, Some(NoticeAction::Send(_))) => notice.text = text.into(),
                None => self.complain(Notice::text(text)),
                _ => {}
            }
        }
        cx.notify();
    }

    /// The focused app shows the text itself; an agent may be out of sight.
    fn written(&mut self, to: Option<Agent>, sent: bool, shell: bool) {
        let offers = !sent && (to.is_some() || self.voice.config().send != "voice");
        let text = match (&to, sent) {
            (Some(agent), true) => t!("send.sent_to", name = agent.label()),
            (Some(agent), false) => t!("send.written_to", name = agent.label()),
            (None, _) if shell => t!("send.written_shell").into(),
            (None, _) => t!("send.written").into(),
        };
        if to.is_some() || offers {
            self.notice =
                Some(Notice { since: Instant::now(), text, action: offers.then_some(NoticeAction::Send(to)) });
        }
    }

    /// Where the user is looking: in the window, or above the bar.
    fn complain(&mut self, notice: Notice) {
        if std::mem::take(&mut self.to_window) {
            self.said = Some(Said::Problem(notice.text));
        } else {
            self.notice = Some(notice);
        }
    }

    fn heard_question(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.to_window) {
            self.phase = Phase::Idle;
            let cut = self.meter.failed().then(|| t!("microphone.unplugged_midway"));
            self.said = Some(Said::Question(text, history::trace(&std::mem::take(&mut self.spoken)), cut));
            cx.notify();
        } else {
            self.ask(text, window, cx);
            if self.meter.failed() {
                self.notice = Some(Notice::text(t!("microphone.unplugged_midway")));
            }
        }
    }

    /// What the bar shows: at rest while it listens for the window.
    fn shown(&self) -> Phase {
        if self.to_window { Phase::Idle } else { self.phase }
    }

    /// The window is in front, on a conversation: what is said there belongs to it.
    fn window_listens(&self, cx: &App) -> bool {
        self.control.as_ref().and_then(|(_, control)| control.upgrade()).is_some_and(|c| c.read(cx).listens())
    }

    /// Records a question for the window. With `hands_free`, silence ends it.
    pub fn listen_for_window(&mut self, hands_free: bool, cx: &mut Context<Self>) {
        if !matches!(self.phase, Phase::Idle | Phase::Typing) {
            return;
        }
        self.start_listening(cx);
        self.to_window = self.phase == Phase::Listening;
        self.said = None;
        self.hovered = false;
        if hands_free && self.mode.is_some() {
            self.voice.end_on_silence();
        }
    }

    /// The user is done speaking to the window.
    pub fn stop_for_window(&mut self, cx: &mut Context<Self>) {
        if self.to_window {
            self.stop_listening(cx);
        }
    }

    pub fn cancel_for_window(&mut self, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.to_window) {
            return;
        }
        if self.mode.is_none() {
            self.speech.send(speech::Command::Stop);
        }
        self.voice.cancel();
        self.resume = Phase::Idle;
        self.end_voice();
        cx.notify();
    }

    pub fn ears(&self) -> Option<Ears> {
        self.to_window.then(|| Ears {
            live: self.meter.live() || self.demo,
            level: if self.demo {
                (self.frame as f32 * 0.9).sin().abs() * (self.frame as f32 * 0.13).sin().abs()
            } else {
                self.meter.level()
            },
            heard: self.heard.clone(),
            transcribing: (self.phase == Phase::Thinking).then(|| self.engine()),
        })
    }

    /// Silence ends the recording: not when Windows itself listens.
    pub fn ends_alone(&self) -> bool {
        self.mode.is_some() && self.pressed.is_none()
    }

    pub fn take_said(&mut self) -> Option<Said> {
        self.said.take()
    }

    /// Where `hand_over` writes: the agent that gets the dictations, else the app the
    /// user was in.
    pub fn writes_in(&self) -> Option<String> {
        if self.demo {
            return Some("Orca".into());
        }
        match &self.target {
            Some(agent) => Some(agent.label()),
            None => self.writes_in.as_ref().filter(|(app, _)| app.exists()).map(|(_, name)| name.clone()),
        }
    }

    /// Writes an answer where the user works. Nothing is sent.
    pub fn hand_over(&mut self, text: String, cx: &mut Context<Self>) {
        let (to, app) = (self.target.clone(), self.writes_in.as_ref().map(|(app, _)| *app));
        let config = self.voice.config().clone();
        let agent = to.clone();
        let writing = cx.background_spawn(async move {
            if let Some(agent) = &agent {
                return voice::write(agent, &text, false).map(|()| false);
            }
            if let Some(app) = app {
                app.bring_to_front();
                // Time for it to take the keyboard.
                std::thread::sleep(Duration::from_millis(200));
            }
            voice::type_in(&text, &config)
        });
        cx.spawn(async move |this, cx| {
            let result = writing.await;
            let _ = this.update(cx, |island, cx| {
                match result {
                    Ok(shell) => island.written(to, false, shell),
                    Err(err) => island.tell(format!("{err:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The recording is over, whatever came out of it.
    fn end_voice(&mut self) {
        self.meter.stop();
        self.heard.clear();
        self.mode = None;
        self.phase = self.resume;
    }

    /// Expands the idle capsule while the mouse is over it and folds it back
    /// shortly after the mouse leaves. Polled: once the window's clickable
    /// region is cut to the island, Windows no longer tells GPUI that the
    /// mouse left.
    fn track_hover(&mut self, cx: &mut Context<Self>) {
        let Some(h) = self.hwnd else { return };
        if self.shown() != Phase::Idle || self.panel_open() {
            self.leave_ticks = 0;
            return;
        }
        let (w, height) = self.window_size();
        let over = h.cursor_over(w, height);
        if over {
            self.leave_ticks = 0;
            self.linger_ticks = 0;
            if !self.hovered {
                // Start the motion first: its origin is read from the old state.
                self.start_motion(1.0);
                self.hovered = true;
                cx.notify();
            }
        } else if self.linger_ticks > 0 {
            self.linger_ticks -= 1;
        } else if self.hovered {
            // ~160 ms of grace so the capsule does not flicker at the edge.
            self.leave_ticks += 1;
            if self.leave_ticks >= 5 {
                self.leave_ticks = 0;
                self.start_motion(0.0);
                self.hovered = false;
                cx.notify();
            }
        }
        if self.motion.is_some_and(|m| m.done()) {
            self.motion = None;
            cx.notify();
        }
    }

    /// Lets the notice go, unless the mouse is on it.
    fn expire_notice(&mut self, cx: &mut Context<Self>) {
        let Some(notice) = &mut self.notice else { return };
        if self.hovered {
            notice.since = Instant::now();
        } else if notice.left().is_zero() {
            // Read the open position before it goes, so the capsule folds back.
            self.start_motion(0.0);
            self.notice = None;
            cx.notify();
        } else if notice.left() < NOTICE_FADE {
            cx.notify();
        }
    }

    fn open_settings(&mut self, cx: &mut Context<Self>) {
        if self.settings.is_some() {
            self.close_settings(cx);
            return;
        }
        let read = cx.background_spawn(async { Settings::read() });
        cx.spawn(async move |this, cx| {
            let settings = read.await;
            let _ = this.update(cx, |island, cx| {
                if matches!(island.phase, Phase::Idle | Phase::Typing) {
                    island.notice = None;
                    island.models = None;
                    island.settings = Some(settings);
                    if orca::installed() {
                        island.look_for_agents(cx);
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn close_settings(&mut self, cx: &mut Context<Self>) {
        if !self.hovered {
            // Read the open position before it goes, so the capsule folds back.
            self.start_motion(0.0);
        }
        self.settings = None;
        cx.notify();
    }

    /// The settings stay open: the sentence now tells what was chosen.
    fn pick(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(settings) = &mut self.settings {
            (settings.entering, settings.message) = (None, None);
        }
        match action {
            Action::EnterKey(at) => self.enter_key(at, window, cx),
            action => self.apply(action),
        }
        cx.notify();
    }

    /// Any choice but a key, which needs to be typed first.
    pub fn apply(&mut self, action: Action) {
        match action {
            Action::Microphone(name) => {
                self.meter.set_wanted(&name);
                self.remember("microphone", name.as_str());
            }
            Action::Provider(at) => self.use_provider(PROVIDERS[at].id),
            Action::Server => self.use_provider(SERVER),
            Action::Assistant(at) => {
                let id = at.map_or("", |at| ASSISTANTS[at].id);
                self.voice.edit(|config| config.assistant = id.into());
                self.remember("assistant", id);
            }
            Action::Model(model) => {
                let Some(who) = self.asking().who else { return };
                self.voice.edit(|config| {
                    config.models.insert(ASSISTANTS[who].id.into(), model);
                });
                self.remember("models", self.voice.config().models.clone());
            }
            Action::Effort(effort) => {
                let Some(who) = self.asking().who else { return };
                self.voice.edit(|config| {
                    config.efforts.insert(ASSISTANTS[who].id.into(), effort.into());
                });
                self.remember("efforts", self.voice.config().efforts.clone());
            }
            Action::Speed(speed) => {
                let Some(who) = self.asking().who else { return };
                self.voice.edit(|config| match speed {
                    "" => _ = config.speeds.remove(ASSISTANTS[who].id),
                    speed => _ = config.speeds.insert(ASSISTANTS[who].id.into(), speed.into()),
                });
                self.remember("speeds", self.voice.config().speeds.clone());
            }
            Action::Language(id) => {
                i18n::choose(id);
                self.untranslated = true;
                self.voice.edit(|config| config.interface = id.into());
                self.remember("interface", id);
                if let Some(tray) = &self.tray {
                    tray.translate();
                }
            }
            Action::Target(agent) => self.target = agent,
            Action::MicStays(seconds) => {
                self.voice.edit(|config| {
                    config.keep_mic_open = seconds.is_none();
                    config.mic_stays_seconds = seconds.unwrap_or_default();
                });
                self.meter.set_stay(self.voice.config());
                self.remember("keep_mic_open", seconds.is_none());
                self.remember("mic_stays_seconds", seconds.unwrap_or_default() as i64);
            }
            Action::Send(id) => {
                self.voice.edit(|config| config.send = id.into());
                self.remember("send", id);
            }
            Action::MouseButton(id) => {
                mouse::watch(id);
                self.voice.edit(|config| config.mouse_button = id.into());
                self.remember("mouse_button", id);
            }
            Action::EnterKey(_) => {}
        }
    }

    pub fn set_web(&mut self, web: bool) {
        self.voice.edit(|config| config.web = web);
        self.remember("web", web);
    }

    pub fn keep_conversations(&mut self, keep: bool) {
        self.voice.edit(|config| config.keep_conversations = keep);
        self.remember("keep_conversations", keep);
    }

    pub fn asking(&self) -> Asking {
        Asking::new(self.voice.config(), &agent::found())
    }

    /// They come and go: one gets installed, signed in, or given a key.
    pub fn look_for_assistants(&self, cx: &mut Context<Self>) {
        let config = self.voice.config().clone();
        let look = cx.background_spawn(async move { agent::look(&config) });
        cx.spawn(async move |this, cx| {
            look.await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    pub fn voice(&self) -> &Voice {
        &self.voice
    }

    pub fn microphone_wanted(&self) -> String {
        self.meter.wanted()
    }

    /// What a dictation tells about the focused app: its name, then its text too.
    pub fn set_context(&mut self, app: bool, text: bool) {
        self.voice.edit(|config| (config.context_app, config.context_text) = (app, text));
        self.remember("context_app", app);
        self.remember("context_text", text);
    }

    /// Their names and keys, as they could be registered.
    pub fn shortcuts(&self) -> [(&'static str, Option<&'static [&'static str]>); 2] {
        [(t!("bar.dictate"), self.dictate.map(|(_, keys)| keys)), (t!("bar.ask"), self.ask.map(|(_, keys)| keys))]
    }

    /// The ordinary window; brought to the front when it is already there.
    /// On that conversation, or on a new one.
    pub fn open_window(&mut self, page: Page, talk: Option<String>, cx: &mut Context<Self>) {
        self.settings = None;
        self.look_for_assistants(cx);
        if let Some((open, control)) = self.control.clone()
            && control.upgrade().is_some()
        {
            // Later: the window asks the island to stop listening, and it is busy now.
            cx.defer(move |cx| {
                let _ = open.update(cx, |_, window, cx| {
                    window.activate_window();
                    let _ = control.update(cx, |control, cx| control.go_to(page, talk, window, cx));
                });
            });
            return;
        }
        let this = cx.weak_entity();
        // Later: its first drawing reads the island, which is busy right now.
        cx.defer(move |cx| {
            let opening = window::open(this.clone(), page, talk, cx);
            cx.spawn(async move |cx| {
                if let Ok((handle, control)) = opening.await {
                    let _ = this.update(cx, |island, _| island.control = Some((handle, control.downgrade())));
                }
            })
            .detach();
        });
        cx.notify();
    }

    fn enter_key(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(settings) = &mut self.settings else { return };
        (settings.entering, settings.message) = (Some(at), None);
        self.key_input.update(cx, |s, cx| s.set_value("", window, cx));
        self.mask_key(true, window, cx);
        window.activate_window();
        let handle = self.key_input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    /// Hides the key being typed, or shows it.
    fn mask_key(&mut self, hidden: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(settings) = &mut self.settings {
            settings.key_shown = !hidden;
        }
        self.key_input.update(cx, |input, cx| input.set_masked(hidden, window, cx));
        cx.notify();
    }

    fn show_menu(&mut self, menu: Menu, cx: &mut Context<Self>) {
        if let Some(settings) = &mut self.settings {
            (settings.menu, settings.pointed, settings.message) = (menu, None, None);
        }
        if menu == Menu::Target {
            self.look_for_agents(cx);
        }
        // A shorter list may leave the mouse outside for a moment.
        self.linger_ticks = LINGER_TICKS;
        cx.notify();
    }

    /// A click gives the keyboard to the bar. The text must still go to the app
    /// the user was writing in, so that app gets it back at once.
    fn give_focus_back(&self) {
        if let (true, Some(app)) = (self.hwnd.is_some_and(Hwnd::in_front), self.behind) {
            // From another thread: the messages it sends would arrive re-entrantly.
            std::thread::spawn(move || app.bring_to_front());
        }
    }

    /// Enter, for the text written last.
    fn send_written(&mut self, to: Option<Agent>, cx: &mut Context<Self>) {
        self.notice = None;
        self.give_focus_back();
        let sending = cx.background_spawn(async move {
            match &to {
                Some(agent) => orca::send(agent),
                None => {
                    // The click took the keyboard: the app gets it back first.
                    std::thread::sleep(Duration::from_millis(120));
                    paste::enter()
                }
            }
        });
        cx.spawn(async move |this, cx| {
            if let Err(err) = sending.await {
                let _ = this.update(cx, |island, cx| {
                    island.tell(t!("send.failed", error = format_args!("{err:#}")));
                    cx.notify();
                });
            }
        })
        .detach();
        cx.notify();
    }

    /// Agents come and go with their terminals.
    fn look_for_agents(&self, cx: &mut Context<Self>) {
        let look = cx.background_spawn(async { orca::look() });
        cx.spawn(async move |this, cx| {
            look.await;
            let _ = this.update(cx, |island, cx| {
                // With its title of now, or without it when its terminal is closed.
                if let Some(target) = island.target.take() {
                    island.target = orca::found().into_iter().find(|agent| agent.is(&target));
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Dictation from a click.
    fn dictate(&mut self, cx: &mut Context<Self>) {
        if self.phase == Phase::Idle {
            self.resume = Phase::Idle;
            self.give_focus_back();
            // The dictation first looks at the app in front: let it come back.
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(60)).await;
                let _ = this.update(cx, |island, cx| {
                    if island.phase == Phase::Idle {
                        island.start_voice(Mode::Dictation, cx);
                        island.voice.end_on_silence();
                    }
                });
            })
            .detach();
        }
    }

    /// True when there was something to leave.
    fn leave_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.models.take().is_some() {
            cx.notify();
            return true;
        }
        let Some(settings) = &mut self.settings else { return false };
        if settings.entering.take().is_some() {
            self.key_input.update(cx, |s, cx| s.set_value("", window, cx));
            cx.notify();
        } else if settings.menu != Menu::Home {
            self.show_menu(Menu::Home, cx);
        } else {
            self.close_settings(cx);
        }
        true
    }

    pub fn use_provider(&mut self, provider: &str) {
        self.voice.choose(provider);
        self.remember("provider", provider);
    }

    fn remember(&mut self, setting: &str, value: impl Into<toml::Value>) {
        if let Err(err) = config::save(setting, value) {
            self.tell(t!("settings.not_kept", error = err));
        }
    }

    /// In the settings while they are open, above the bar otherwise.
    fn tell(&mut self, message: String) {
        match &mut self.settings {
            Some(settings) => settings.message = Some(message),
            None => self.notice = Some(Notice::text(message)),
        }
    }

    /// Tries the key, then lets Windows keep it. An empty one erases what was kept.
    fn submit_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.settings.as_mut().and_then(|s| s.entering.take()) else { return };
        let provider = &PROVIDERS[at];
        let key = self.key_input.read(cx).value().trim().to_string();
        self.key_input.update(cx, |s, cx| s.set_value("", window, cx));
        cx.notify();
        if key.is_empty() {
            let erased = keys::set(provider.id, "");
            let in_file = keys::in_file(provider.variable).is_some();
            if erased.is_ok() && !in_file {
                if let Some(settings) = &mut self.settings {
                    settings.keys[at] = false;
                }
                // Back to the automatic choice: another key, or our server.
                self.use_provider("");
                self.look_for_assistants(cx);
            }
            self.tell(match erased {
                Ok(()) if in_file => t!("key.in_file", name = provider.name),
                Ok(()) => t!("key.erased", name = provider.name),
                Err(err) => t!("key.not_erased", name = provider.name, error = err),
            });
            return;
        }
        self.tell(t!("key.checking", name = provider.name));
        let check = cx.background_spawn(async move { Cloud::new(provider, &key).accept() });
        cx.spawn(async move |this, cx| {
            let result = check.await;
            let _ = this.update(cx, |island, cx| {
                match result {
                    Ok(()) => {
                        if let Some(settings) = &mut island.settings {
                            settings.keys[at] = true;
                        }
                        island.use_provider(provider.id);
                        island.look_for_assistants(cx);
                        island.tell(t!("key.ready", name = provider.name));
                    }
                    Err(err) => island.tell(t!("key.rejected", error = format_args!("{err:#}"))),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Starts moving the capsule towards `to` from wherever it is now.
    fn start_motion(&mut self, to: f32) {
        // Keep the current speed when reversing mid-way: no jolt.
        let velocity = self.motion.map(|m| m.velocity_now()).unwrap_or(0.0);
        let from = self.capsule_progress();
        self.motion = Some(HoverMotion { start: Instant::now(), from, to, velocity });
    }

    /// 0 = resting capsule, 1 = open pill.
    fn capsule_progress(&self) -> f32 {
        if self.notice.is_some() || self.settings.is_some() {
            return 1.0;
        }
        match self.motion {
            Some(m) => m.progress(),
            None if self.hovered => 1.0,
            None => 0.0,
        }
    }

    fn panel_open(&self) -> bool {
        !self.turns.is_empty() || self.pending.is_some()
    }

    /// Logical size of the visible (and clickable) shape, bottom-centred in
    /// the window.
    fn window_size(&self) -> (f32, f32) {
        if self.panel_open() {
            return (PANEL_W, self.panel_h.get());
        }
        match self.shown() {
            Phase::Idle if self.settings.is_some() => {
                (PILL_W + 20.0, self.menu_height() + self.notice_height() + PILL_H + 14.0)
            }
            Phase::Idle if self.notice.is_some() => (PILL_W + 20.0, self.notice_height() + PILL_H + 14.0),
            // Wide while open or still folding, so the fold is not clipped.
            Phase::Idle if self.hovered || self.motion.is_some() => (PILL_W + 20.0, 56.0),
            // Resting: just the capsule plus a few pixels to grab it by.
            Phase::Idle => (84.0, 36.0),
            Phase::Listening | Phase::Thinking => (PILL_W + 20.0, 56.0),
            Phase::Typing => (460.0, 64.0),
        }
    }

    fn start_listening(&mut self, cx: &mut Context<Self>) {
        if self.phase == Phase::Listening || self.phase == Phase::Thinking {
            return;
        }
        self.resume = Phase::Idle;
        if self.voice.ready() {
            self.start_voice(Mode::Question, cx);
            return;
        }
        self.listen(cx);
        self.meter.start();
        self.speech.send(speech::Command::Start);
    }

    fn start_voice(&mut self, mode: Mode, cx: &mut Context<Self>) {
        self.listen(cx);
        self.mode = Some(mode);
        let to = self.target.clone().filter(|_| mode == Mode::Dictation);
        self.voice.start(mode, self.meter.record(), to);
    }

    fn listen(&mut self, cx: &mut Context<Self>) {
        self.phase = Phase::Listening;
        self.settings = None;
        self.over = None;
        self.mode = None;
        self.pressed = None;
        self.notice = None;
        self.to_window = false;
        self.spoken.clear();
        self.heard.clear();
        self.levels = VecDeque::from(vec![0.0; BAR_COUNT]);
        cx.notify();
    }

    /// Stops listening; the transcript arrives as an event.
    fn stop_listening(&mut self, cx: &mut Context<Self>) {
        if self.phase != Phase::Listening {
            return;
        }
        self.pressed = None;
        if self.mode == Some(Mode::Dictation) {
            self.give_focus_back();
        }
        // With our server, the session itself decides when the sound ends.
        self.voice.release();
        if self.mode.is_none() {
            self.meter.stop();
        }
        self.phase = Phase::Thinking;
        if self.mode.is_none() {
            self.speech.send(speech::Command::Stop);
        }
        cx.notify();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.mode == Some(Mode::Dictation) {
            self.voice.cancel();
            self.end_voice();
            cx.notify();
            return;
        }
        if self.phase == Phase::Listening && self.mode.is_some() {
            self.voice.cancel();
            self.end_voice();
            if self.panel_open() {
                cx.notify();
                return;
            }
            // `close` returns to the open capsule when it leaves a bar.
            self.phase = Phase::Listening;
        } else if self.phase == Phase::Listening {
            self.meter.stop();
            self.speech.send(speech::Command::Stop);
            self.heard.clear();
            // In a conversation, only the recording is dropped.
            if self.panel_open() {
                self.phase = Phase::Idle;
                cx.notify();
                return;
            }
        }
        self.close(cx);
    }

    /// Gives up on the pending question and keeps the conversation.
    fn stop_answer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.voice.cancel();
        self.mode = None;
        self.generation += 1;
        self.pending = None;
        self.phase = if self.turns.is_empty() { Phase::Typing } else { Phase::Idle };
        self.focus_input(window, cx);
        cx.notify();
    }

    /// Sends what is typed in the input.
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let question = self.input.read(cx).value().to_string();
        self.input.update(cx, |s, cx| s.set_value("", window, cx));
        self.spoken.clear();
        self.ask(question, window, cx);
    }

    /// Asks the last question again, in place of its failed answer.
    fn retry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(turn) = self.turns.pop() {
            self.ask(turn.question, window, cx);
        }
    }

    /// Back to idle. Leaving the typing, listening or thinking bar returns to
    /// the open capsule, for long enough to pick another action; leaving the
    /// answer panel returns to the resting one.
    fn close(&mut self, cx: &mut Context<Self>) {
        self.settings = None;
        self.models = None;
        let from_bar = self.phase != Phase::Idle && !self.panel_open();
        self.meter.stop();
        self.voice.cancel();
        self.mode = None;
        self.generation += 1;
        self.phase = Phase::Idle;
        self.pending = None;
        self.turns.clear();
        self.notice = None;
        self.hovered = from_bar;
        self.linger_ticks = if from_bar { LINGER_TICKS } else { 0 };
        self.leave_ticks = 0;
        self.motion = None;
        self.conversation.clear();
        self.talk = history::new_id();
        cx.notify();
    }

    fn start_typing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.phase = Phase::Typing;
        self.notice = None;
        self.settings = None;
        self.focus_input(window, cx);
        cx.notify();
    }

    fn focus_input(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.activate_window();
        let handle = self.input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    }

    fn ask(&mut self, question: String, window: &mut Window, cx: &mut Context<Self>) {
        let question = question.trim().to_string();
        if question.is_empty() {
            return;
        }
        self.phase = Phase::Thinking;
        self.notice = None;
        self.settings = None;
        self.models = None;
        if !self.panel_open() {
            // Not laid out yet: allow the full height until it is measured.
            self.panel_h.set(PANEL_MAX_H);
        }
        self.pending = Some(question.clone());
        self.asked_at = Instant::now();
        self.copied = false;
        self.scroll.scroll_to_bottom();
        // The input is replaced while waiting: keep Escape working.
        window.focus(&self.focus, cx);
        let generation = self.generation;
        let mut conversation = self.conversation.clone();
        let voice = history::trace(&std::mem::take(&mut self.spoken));
        let config = self.voice.config().clone();
        let task = cx.background_spawn(async move {
            let reply = conversation.ask(&question, &config).map_err(Failure::from);
            (conversation, question, reply)
        });
        let own = window.window_handle();
        cx.spawn(async move |this, cx| {
            let (conversation, question, reply) = task.await;
            let _ = Self::in_own_window(&this, own, cx, |island, window, cx| {
                if island.generation != generation {
                    return;
                }
                if let Ok(reply) = &reply {
                    let (question, by) = (question.clone(), conversation.by().to_string());
                    let exchange = Exchange { question, reply: reply.clone(), by, voice };
                    let keep = island.voice.config().keep_conversations;
                    history::add(&island.talk, &exchange, conversation.clone(), keep);
                    island.notice = conversation.note().map(Notice::text);
                    island.conversation = conversation;
                }
                island.pending = None;
                island.phase = Phase::Idle;
                island.turns.push(Turn { question, reply });
                // Read a long answer from its start.
                island.scroll.scroll_to_top_of_item(island.turns.len() - 1);
                island.focus_input(window, cx);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    // ---------------------------------------------------------------- render

    fn icon_button(
        id: &'static str,
        icon: &'static str,
        filled: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        Self::icon_button_sized(id, icon, filled, 32., on_click)
    }

    fn icon_button_sized(
        id: &'static str,
        icon: &'static str,
        filled: bool,
        size: f32,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        let (bg, fg, hover) = if filled {
            (rgb(color::FOREGROUND), color::BACKGROUND, 0xffffffff)
        } else {
            (rgba(0x00000000), color::MUTED_FG, color::SECONDARY)
        };
        div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(size))
            .rounded_full()
            .bg(bg)
            .cursor_pointer()
            .hover(move |s| s.bg(rgba(hover)))
            .child(if icon == ICON_STOP {
                div().size(px(size * 0.34)).rounded(px(2.5)).bg(rgb(fg)).into_any_element()
            } else {
                svg().path(icon).size(px((size * 0.44).min(14.))).text_color(rgb(fg)).into_any_element()
            })
            // A press on a button must not start dragging the island.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(on_click)
    }

    /// Left mouse down on the island's background drags the window.
    fn drag(&self) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
        let hwnd = self.hwnd;
        move |_, _, _| {
            if let Some(h) = hwnd {
                h.start_drag();
            }
        }
    }

    pub fn kbd(label: &'static str) -> impl IntoElement {
        div()
            .px(px(5.))
            .h(px(18.))
            .flex()
            .items_center()
            .rounded(px(4.))
            .border_1()
            .border_color(rgba(color::BORDER))
            .bg(rgba(color::SECONDARY))
            .text_size(px(10.))
            .text_color(rgb(color::MUTED_FG))
            .child(i18n::key(label))
    }

    /// Live waveform. While the room is quiet the bars breathe gently
    /// instead of collapsing into a dotted line.
    fn bars(&self, fill: u32) -> impl IntoElement {
        let t = self.frame as f32 * 0.18;
        div().flex().items_center().gap(px(2.)).h(px(22.)).children(self.levels.iter().enumerate().map(|(i, level)| {
            let idle = 0.10 + 0.07 * (t + i as f32 * 0.55).sin();
            let height = 4. + level.max(idle) * 18.;
            div().w(px(3.)).h(px(height)).rounded_full().bg(rgb(fill))
        }))
    }

    /// The brand mark: five still bars, as on the resting capsule.
    pub fn mark(fill: u32) -> impl IntoElement {
        div().flex().items_center().gap(px(2.)).children(
            [4.0, 8.0, 12.0, 8.0, 4.0].map(move |height| div().w(px(2.)).h(px(height)).rounded_full().bg(rgb(fill))),
        )
    }

    /// Puts the blurred glass exactly behind the element this is a child of,
    /// inside its 1 px border.
    fn glass(&self, radius: f32) -> impl IntoElement {
        let glass = self.glass.clone();
        canvas(
            move |bounds, window, _| {
                if let Some(glass) = &glass {
                    let scale = window.scale_factor();
                    let [x, y, w, h] = [bounds.origin.x, bounds.origin.y, bounds.size.width, bounds.size.height]
                        .map(|v| f32::from(v) * scale);
                    glass.set_shape(x, y, w, h, (radius - 1.) * scale);
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    /// A surface tint: see-through over glass, solid when there is none.
    fn tint(&self, over_glass: u32) -> Rgba {
        rgba(if self.glass.is_some() { over_glass } else { color::PANEL_SOLID })
    }

    /// Shared shell for every pill state.
    fn pill(&self, width: f32) -> Div {
        div()
            .w(px(width))
            .h(px(44.))
            .px(px(5.))
            .flex()
            .items_center()
            .gap(px(8.))
            .relative()
            .rounded_full()
            .bg(self.tint(color::PILL))
            .child(self.glass(PILL_H / 2.))
            .border_1()
            .border_color(rgba(color::EDGE))
            .text_size(px(13.))
            .text_color(rgb(color::FOREGROUND))
            .on_mouse_down(MouseButton::Left, self.drag())
    }

    /// Shown above the bar, or above the composer during a conversation.
    fn render_notice(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.notice.clone().map(|notice| {
            // « C'est écrit » comes back after every dictation: one line, one button.
            let sends = matches!(notice.action, Some(NoticeAction::Send(_)));
            div()
                .opacity(notice.opacity())
                .p(px(12.))
                .flex()
                .when(!sends, |s| s.flex_col())
                .when(sends, |s| s.items_center())
                .gap(px(10.))
                .rounded(px(12.))
                .bg(rgb(color::BACKGROUND))
                .border_1()
                .border_color(rgba(color::BORDER))
                .text_size(px(12.))
                .line_height(px(18.))
                .text_color(rgb(color::MUTED_FG))
                .child(div().min_w_0().when(sends, |s| s.flex_1()).child(notice.text))
                .children(notice.action.map(|action| {
                    let label = match action {
                        NoticeAction::Open(label, _) => label,
                        NoticeAction::Send(_) => t!("send.now"),
                    };
                    div()
                        .flex()
                        .flex_none()
                        .gap(px(8.))
                        .child(
                            div()
                                .id("notice-action")
                                .px(px(10.))
                                .h(px(26.))
                                .flex()
                                .items_center()
                                .rounded(px(6.))
                                .bg(rgb(color::FOREGROUND))
                                .text_color(rgb(color::BACKGROUND))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgb(0xffffff)))
                                .child(label)
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, _, cx| match action.clone() {
                                    NoticeAction::Open(_, url) => cx.open_url(url),
                                    NoticeAction::Send(to) => this.send_written(to, cx),
                                })),
                        )
                        .children((!sends).then(|| {
                            div()
                                .id("notice-close")
                                .px(px(10.))
                                .h(px(26.))
                                .flex()
                                .items_center()
                                .rounded(px(6.))
                                .border_1()
                                .border_color(rgba(color::BORDER))
                                .text_color(rgb(color::FOREGROUND))
                                .cursor_pointer()
                                .hover(|s| s.bg(rgba(color::SECONDARY)))
                                .child(t!("bar.later"))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.notice = None;
                                    cx.notify();
                                }))
                        }))
                }))
                .into_any_element()
        })
    }

    /// Enough for the notice above the bar: about 60 letters fit on a line.
    fn notice_height(&self) -> f32 {
        self.notice.as_ref().map_or(0.0, |notice| {
            let count = notice.text.chars().count();
            match notice.action {
                Some(NoticeAction::Send(_)) => (count.div_ceil(42) as f32 * 18.0).max(26.0) + 26.0,
                Some(_) => count.div_ceil(54) as f32 * 18.0 + 70.0,
                None => count.div_ceil(54) as f32 * 18.0 + 34.0,
            }
        })
    }

    fn render_idle(&self, cx: &mut Context<Self>) -> AnyElement {
        let notice = self.render_notice(cx).map(|notice| div().w(px(PILL_W)).child(notice));
        let bar = match &self.settings {
            Some(settings) => self.render_open_bar(settings, cx),
            None => self.render_capsule(self.capsule_progress(), cx),
        };
        div()
            .id("idle")
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_end()
            .gap(px(6.))
            .children(notice)
            .child(bar)
            .into_any_element()
    }

    /// The bar with its menu: one piece of glass that has grown upwards, not a
    /// second box above it.
    fn render_open_bar(&self, settings: &Settings, cx: &mut Context<Self>) -> AnyElement {
        let height = self.menu_height();
        let menu = self.render_menu(settings, cx).h(px(height)).overflow_hidden();
        let menu = menu.with_animation(
            ElementId::Name(format!("menu-{:?}-{}", settings.menu, settings.entering.is_some()).into()),
            Animation::new(Duration::from_millis(180)).with_easing(ease_out_quint()),
            {
                let first = settings.menu == Menu::Home;
                // It grows once. Inside, only the content changes.
                move |menu, t| if first { menu.h(px(height * t)).opacity(t) } else { menu.opacity(t) }
            },
        );
        div()
            .relative()
            .w(px(PILL_W))
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(PILL_H / 2.))
            .bg(linear_gradient(
                180.,
                linear_color_stop(self.tint(color::PANEL_TOP), 0.),
                linear_color_stop(self.tint(color::PANEL), 1.),
            ))
            .child(self.glass(PILL_H / 2.))
            .border_1()
            .border_color(rgba(color::EDGE))
            .text_color(rgb(color::FOREGROUND))
            .child(menu)
            .child(div().mx(px(14.)).h(px(1.)).bg(rgba(color::BORDER)))
            .child(
                div()
                    // The hairline and the border above take the place of the pill's own.
                    .h(px(PILL_H - 2.))
                    .px(px(5.))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .cursor_move()
                    .on_mouse_down(MouseButton::Left, self.drag())
                    .children(self.bar_parts(1.0, cx)),
            )
            .into_any_element()
    }

    /// Microphones, « Automatique » first, then who turns the voice into text.
    pub fn choices(&self, settings: &Settings) -> [Vec<Choice>; 2] {
        let list = &settings.microphones;
        let wanted = self.meter.wanted();
        let used = audio::choose(list, &wanted);
        // The wanted one may be unplugged: nothing but « Automatique » applies then.
        let picked =
            used.filter(|at| !wanted.is_empty() && list[*at].name.to_lowercase().contains(&wanted.to_lowercase()));
        let effect = |kind| match kind {
            Kind::Usb => t!("microphone.good_sound"),
            Kind::Wireless => t!("microphone.muffled"),
            Kind::Other => "",
        };
        let auto = Choice {
            title: t!("menu.automatic").into(),
            says: match used {
                Some(at) => {
                    t!("microphone.automatic", name = short_name(&list[at].name), effect = effect(list[at].kind))
                }
                None => t!("microphone.none_listed").into(),
            },
            picked: picked.is_none(),
            in_use: false,
            dim: used.is_none(),
            aside: if used.is_none() { Aside::Text(t!("microphone.missing")) } else { Aside::Nothing },
            action: Action::Microphone(String::new()),
        };
        let microphones = list.iter().enumerate().take(MAX_MICROPHONES).map(|(at, microphone)| Choice {
            title: short_name(&microphone.name),
            says: match microphone.kind {
                Kind::Other => t!("microphone.always").into(),
                kind => t!("microphone.always_with", effect = effect(kind)),
            },
            picked: picked == Some(at),
            in_use: picked.is_none() && used == Some(at),
            dim: false,
            aside: Aside::Nothing,
            action: Action::Microphone(microphone.name.clone()),
        });

        let current = self.voice.cloud().map(|cloud| cloud.provider.id);
        let providers = PROVIDERS.iter().enumerate().map(|(at, provider)| {
            let (name, has_key, picked) = (provider.name, settings.keys[at], current == Some(provider.id));
            Choice {
                title: name.into(),
                says: if has_key { t!("voice.cloud", name = name) } else { t!("voice.cloud_needs_key", name = name) },
                picked,
                in_use: false,
                dim: !has_key,
                aside: match (has_key, picked) {
                    (false, _) => Aside::Text(t!("key.add")),
                    (true, true) => Aside::EditKey(at),
                    (true, false) => Aside::Nothing,
                },
                action: if has_key { Action::Provider(at) } else { Action::EnterKey(at) },
            }
        });
        let on = self.voice.server_ready();
        let server = Choice {
            title: t!("server.mine").into(),
            says: if on { t!("voice.server_on") } else { t!("voice.server_off") }.into(),
            picked: current.is_none(),
            in_use: false,
            dim: !on,
            aside: if on { Aside::Nothing } else { Aside::Text(t!("server.off")) },
            action: Action::Server,
        };
        [std::iter::once(auto).chain(microphones).collect(), providers.chain([server]).collect()]
    }

    /// The focused app, then the agents running in Orca.
    fn target_choices(&self) -> Vec<Choice> {
        let choice = |title: String, says: String, to: Option<Agent>| Choice {
            title,
            says,
            picked: match (&self.target, &to) {
                (Some(target), Some(to)) => target.is(to),
                (target, to) => target.is_none() && to.is_none(),
            },
            in_use: false,
            dim: false,
            aside: to.as_ref().map_or(Aside::Nothing, |agent| Aside::Project(agent.project.clone())),
            action: Action::Target(to),
        };
        let found = orca::found();
        let says = match (found.is_empty(), orca::looked()) {
            (false, _) => t!("send.focused_app_says"),
            (_, true) => t!("send.no_agent"),
            _ => t!("send.looking"),
        };
        let focused = choice(t!("send.focused_app").into(), says.into(), None);
        let agents = found.into_iter().take(MAX_AGENTS);
        let agents = agents.map(|agent| {
            let says = t!("send.agent_says", details = agent.details());
            choice(agent.title().to_string(), says, Some(agent))
        });
        std::iter::once(focused).chain(agents).collect()
    }

    fn menu_choices(&self, settings: &Settings) -> Vec<Choice> {
        let [microphones, voice] = self.choices(settings);
        match settings.menu {
            Menu::Home => vec![],
            Menu::Target => self.target_choices(),
            Menu::Microphone => microphones,
            Menu::Voice => voice,
            Menu::Answers => self.assistant_choices(),
        }
    }

    fn menu_height(&self) -> f32 {
        let Some(settings) = &self.settings else { return 0.0 };
        match settings.menu {
            _ if settings.entering.is_some() => MENU_PAD + MENU_ROW_H + 50.0,
            Menu::Home => 2.0 * MENU_PAD + (5.0 + f32::from(u8::from(orca::installed()))) * MENU_ROW_H + 9.0,
            _ => MENU_PAD + MENU_ROW_H + self.menu_choices(settings).len() as f32 * MENU_ROW_H + MENU_SAYS_H,
        }
    }

    /// What is in use, then one list at a time.
    fn render_menu(&self, settings: &Settings, cx: &mut Context<Self>) -> Div {
        let menu = div().flex_none().flex().flex_col().px(px(MENU_PAD)).pt(px(MENU_PAD)).text_size(px(13.));
        if let Some(at) = settings.entering {
            return menu
                .child(Self::menu_title(t!("key.of", name = PROVIDERS[at].name), cx))
                .child(self.render_key(cx));
        }
        if settings.menu == Menu::Home {
            let [microphones, voice] = self.choices(settings);
            let asking = self.asking();
            let microphone = microphones.iter().find(|c| c.in_use).or(microphones.iter().find(|c| c.picked));
            let voice = voice.into_iter().find(|c| c.picked).map_or(String::new(), |c| c.title);
            let none = audio_is_missing(settings);
            let microphone =
                if none { t!("menu.none").into() } else { microphone.map_or(String::new(), |c| c.title.clone()) };
            let answers = asking.who.map_or(t!("menu.nobody").into(), |at| ASSISTANTS[at].name());
            let target = self.target.as_ref().map_or(t!("send.focused_app").into(), Agent::label);
            return menu
                .children(orca::installed().then(|| self.menu_line(t!("send.where"), target, false, Menu::Target, cx)))
                .child(self.menu_line(t!("menu.microphone"), microphone, none, Menu::Microphone, cx))
                .child(self.menu_line(t!("bar.transcribing"), voice, false, Menu::Voice, cx))
                .child(self.menu_line(t!("menu.answers"), answers, asking.who.is_none(), Menu::Answers, cx))
                .child(div().mx(px(8.)).my(px(4.)).h(px(1.)).bg(rgba(color::BORDER)))
                .child(
                    Self::menu_row("conversations")
                        .child(t!("talk.list"))
                        .on_click(cx.listener(|this, _, _, cx| this.open_window(Page::Talk, None, cx))),
                )
                .child(
                    Self::menu_row("all-settings")
                        .text_color(rgb(color::MUTED_FG))
                        .child(t!("menu.all"))
                        .on_click(cx.listener(|this, _, _, cx| this.open_window(Page::Settings, None, cx))),
                );
        }

        let title = match settings.menu {
            Menu::Target => t!("send.where"),
            Menu::Microphone => t!("menu.microphone"),
            Menu::Voice => t!("bar.transcribing"),
            _ => t!("menu.answers"),
        };
        let choices = self.menu_choices(settings);
        let pointed = settings.pointed.and_then(|(_, at)| choices.get(at));
        let says = match (pointed, &settings.message) {
            (Some(choice), _) => choice.says.clone(),
            (None, Some(message)) => message.clone(),
            _ => choices.iter().find(|c| c.picked).map_or(String::new(), |c| c.says.clone()),
        };
        let rows: Vec<_> =
            choices.into_iter().enumerate().map(|(at, choice)| self.menu_choice(at, choice, cx)).collect();
        menu.child(Self::menu_title(title.to_string(), cx)).children(rows).child(
            div()
                .px(px(10.))
                .pt(px(7.))
                .text_size(px(12.))
                .line_height(px(17.))
                .text_color(rgb(color::MUTED_FG))
                .child(says),
        )
    }

    fn menu_row(id: impl Into<ElementId>) -> Stateful<Div> {
        div()
            .id(id)
            .flex_none()
            .h(px(MENU_ROW_H))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(px(10.))
            .cursor_pointer()
            .hover(|s| s.bg(rgba(color::SECONDARY)).text_color(rgb(color::FOREGROUND)))
            // A press here must not drag the island.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
    }

    /// A setting and what it is now.
    fn menu_line(
        &self,
        name: &'static str,
        value: String,
        wrong: bool,
        menu: Menu,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        Self::menu_row(name)
            .child(div().flex_none().child(name))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .justify_end()
                    .text_color(rgb(if wrong { color::WARNING } else { color::MUTED_FG }))
                    .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(value)),
            )
            .child(svg().path(ICON_MORE).flex_none().size(px(13.)).text_color(rgb(color::MUTED_FG)))
            .on_click(cx.listener(move |this, _, _, cx| this.show_menu(menu, cx)))
    }

    /// The name of the list, which is also the way back.
    fn menu_title(title: String, cx: &mut Context<Self>) -> impl IntoElement {
        Self::menu_row("menu-back")
            .pl(px(6.))
            .gap(px(4.))
            .font_weight(FontWeight::MEDIUM)
            .child(svg().path(ICON_BACK).flex_none().size(px(15.)).text_color(rgb(color::MUTED_FG)))
            .child(title)
            .on_click(cx.listener(|this, _, window, cx| {
                this.leave_settings(window, cx);
            }))
    }

    fn menu_choice(&self, at: usize, choice: Choice, cx: &mut Context<Self>) -> AnyElement {
        let action = choice.action;
        let edit = match choice.aside {
            Aside::EditKey(provider) => Some(Self::icon_button_sized(
                "edit-key",
                ICON_EDIT,
                false,
                24.,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.enter_key(provider, window, cx);
                }),
            )),
            _ => None,
        };
        let aside = match choice.aside {
            Aside::Text(text) => {
                Some(div().flex_none().text_size(px(12.)).text_color(rgb(color::MUTED_FG)).child(text))
            }
            Aside::Project(name) => Some(
                div()
                    .flex_none()
                    .max_w(px(130.))
                    .text_size(px(12.))
                    .text_color(rgb(color::MUTED_FG))
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(name),
            ),
            _ => None,
        };
        // One mark only: the sentence below tells what « Automatique » settled on.
        let mark = choice.picked.then(|| Self::small_mark(color::ACCENT));
        Self::menu_row(("menu-choice", at))
            // Under the title, not under its arrow.
            .pl(px(25.))
            .text_color(rgb(if choice.dim { color::MUTED_FG } else { color::FOREGROUND }))
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(choice.title))
            .children(aside)
            .children(edit)
            .children(mark)
            .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                let Some(settings) = &mut this.settings else { return };
                if *over {
                    settings.pointed = Some((0, at));
                } else if settings.pointed == Some((0, at)) {
                    settings.pointed = None;
                }
                cx.notify();
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(settings) = &mut this.settings {
                    settings.pointed = None;
                }
                this.pick(action.clone(), window, cx)
            }))
            .into_any_element()
    }

    /// « Automatique », then whoever is there, and the chosen one even if it is not.
    pub fn assistant_choices(&self) -> Vec<Choice> {
        let asking = self.asking();
        let found = agent::found();
        let ready = |at: usize| found.get(at).is_some_and(|f| f.state == State::Ready);
        let current = asking.who.map_or(String::new(), |at| t!("assistant.now", name = ASSISTANTS[at].name()));
        let mut choices = vec![Choice {
            title: t!("menu.automatic").into(),
            says: if found.is_empty() {
                t!("assistant.looking").into()
            } else if asking.who.is_none() {
                t!("assistant.nobody").into()
            } else {
                t!("assistant.automatic", current = current)
            },
            picked: asking.automatic,
            in_use: false,
            dim: false,
            aside: Aside::Nothing,
            action: Action::Assistant(None),
        }];
        choices.extend(ASSISTANTS.iter().enumerate().filter_map(|(at, assistant)| {
            let picked = !asking.automatic && asking.who == Some(at);
            (picked || ready(at)).then(|| Choice {
                title: assistant.name(),
                says: if ready(at) || found.is_empty() {
                    assistant.says()
                } else {
                    t!("assistant.unavailable", name = assistant.name())
                },
                picked,
                in_use: asking.automatic && asking.who == Some(at),
                dim: !ready(at),
                aside: Aside::Nothing,
                action: Action::Assistant(Some(at)),
            })
        }));
        choices
    }

    /// Models, then efforts, of whoever answers. `config.toml` may name others:
    /// none is picked then.
    pub fn model_choices(&self) -> [Vec<Choice>; 2] {
        let asking = self.asking();
        let choice = |title: &str, says: &str, picked, action| Choice {
            title: title.into(),
            says: says.into(),
            picked,
            in_use: false,
            dim: false,
            aside: Aside::Nothing,
            action,
        };
        let models = asking.models.iter();
        let models = models.map(|m| choice(&m.name, &m.says, m.id == asking.model, Action::Model(m.id.clone())));
        let efforts = asking.efforts().into_iter();
        let efforts = efforts.map(|e| choice(e.name(), e.says(), e.id == asking.effort, Action::Effort(e.id)));
        [models.collect(), efforts.collect()]
    }

    /// Who answers, then the same two columns and sentence as the settings, above
    /// the composer.
    fn render_models(&self, pointed: Option<(usize, usize)>, cx: &mut Context<Self>) -> AnyElement {
        let asking = self.asking();
        let assistants = self.assistant_choices();
        let choices = self.model_choices();
        let picked = |list: &[Choice]| list.iter().find(|c| c.picked).map_or(String::new(), |c| c.says.clone());
        let says = match pointed {
            Some((ASSISTANT_COLUMN, at)) => assistants.get(at).map(|c| c.says.clone()),
            Some((column, at)) => choices[column - MODEL_COLUMN].get(at).map(|c| c.says.clone()),
            None => None,
        };
        let says = says.filter(|says| !says.is_empty()).unwrap_or_else(|| {
            let parts = [picked(&choices[0]), picked(&choices[1])].into_iter().filter(|says| !says.is_empty());
            let both = parts.collect::<Vec<_>>().join(" ");
            if both.is_empty() { picked(&assistants) } else { both }
        });

        let pills = assistants.into_iter().enumerate().map(|(at, choice)| {
            let action = choice.action;
            div()
                .id(("assistant", at))
                .h(px(26.))
                .px(px(10.))
                .flex()
                .items_center()
                .rounded_full()
                .border_1()
                .border_color(rgba(if choice.in_use { color::BORDER } else { 0 }))
                .when(choice.picked, |s| s.bg(rgba(color::BUBBLE)))
                .when(!choice.picked, |s| s.hover(|s| s.bg(rgba(color::SECONDARY))))
                .text_color(rgb(if choice.picked && !choice.dim { color::FOREGROUND } else { color::MUTED_FG }))
                .cursor_pointer()
                .child(choice.title)
                .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                    let Some(pointed) = &mut this.models else { return };
                    let here = Some((ASSISTANT_COLUMN, at));
                    if *over {
                        *pointed = here;
                    } else if *pointed == here {
                        *pointed = None;
                    }
                    cx.notify();
                }))
                .on_click(cx.listener(move |this, _, window, cx| this.pick(action.clone(), window, cx)))
        });
        let pills =
            div().px(px(10.)).pt(px(8.)).pb(px(4.)).flex().flex_wrap().gap(px(2.)).text_size(px(12.)).children(pills);

        let mut columns = div().flex().gap(px(8.)).px(px(8.));
        for (column, (title, choices)) in [t!("window.model"), t!("window.effort")].into_iter().zip(choices).enumerate()
        {
            if choices.is_empty() {
                continue;
            }
            let column = column + MODEL_COLUMN;
            let heading = |text: String| {
                div()
                    .h(px(TITLE_H))
                    .pl(px(34.))
                    .flex()
                    .flex_none()
                    .items_center()
                    .text_size(px(12.))
                    .text_color(rgb(color::MUTED_FG))
                    .child(text)
            };
            let mut rows: Vec<AnyElement> = Vec::new();
            let mut group = "";
            for (at, choice) in choices.into_iter().enumerate() {
                let its =
                    if column == MODEL_COLUMN { asking.models.get(at).map_or("", |m| m.group.as_str()) } else { "" };
                if its != group {
                    group = its;
                    rows.push(heading(agent::group_name(its)).into_any_element());
                }
                rows.push(self.render_choice(column, at, choice, cx));
            }
            // A list in parts has its own titles.
            let title = (group.is_empty()).then(|| heading(title.to_string()));
            let list_h = MODEL_ROWS * ROW_H + if title.is_none() { TITLE_H } else { 0. };
            let rows = div()
                .id(("models", column))
                // The same for all: the names above must not move under the mouse.
                .h(px(list_h))
                .overflow_y_scroll()
                .child(div().flex().flex_col().children(rows));
            columns = columns.child(div().flex_1().min_w_0().flex().flex_col().children(title).child(rows));
        }
        div()
            .mb(px(8.))
            .flex()
            .flex_col()
            .rounded(px(16.))
            .bg(rgb(color::BACKGROUND))
            .border_1()
            .border_color(rgba(color::BORDER))
            .child(pills)
            .child(columns)
            .child(
                div()
                    .mt(px(6.))
                    .h(px(58.))
                    .px(px(16.))
                    .pt(px(9.))
                    .border_t_1()
                    .border_color(rgba(color::BORDER))
                    .text_size(px(12.5))
                    .line_height(px(19.))
                    .child(says),
            )
            .into_any_element()
    }

    fn render_choice(&self, column: usize, at: usize, choice: Choice, cx: &mut Context<Self>) -> AnyElement {
        let action = choice.action;
        // The voice is here: the brand mark rather than a tick.
        let mark = div().w(px(18.)).flex().flex_none().justify_center();
        let mark = match (choice.picked, choice.in_use) {
            (true, _) => mark.child(Self::small_mark(color::ACCENT)),
            (_, true) => mark.child(Self::small_mark(color::MUTED_FG)),
            _ => mark,
        };
        let aside = match choice.aside {
            Aside::Nothing | Aside::Project(_) => None,
            Aside::Text(text) => Some(
                div().flex_none().text_size(px(11.5)).text_color(rgb(color::MUTED_FG)).child(text).into_any_element(),
            ),
            Aside::EditKey(provider) => Some(
                Self::icon_button_sized(
                    "edit-key",
                    ICON_EDIT,
                    false,
                    24.,
                    cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.enter_key(provider, window, cx);
                    }),
                )
                .into_any_element(),
            ),
        };
        div()
            .id(ElementId::Name(format!("choice-{column}-{at}").into()))
            .h(px(ROW_H))
            .pl(px(8.))
            .pr(px(8.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(px(8.))
            .cursor_pointer()
            .text_size(px(13.))
            .text_color(rgb(if choice.dim { color::MUTED_FG } else { color::FOREGROUND }))
            .hover(|s| s.bg(rgba(color::SECONDARY)))
            .child(mark)
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(choice.title))
            .children(aside)
            // A press here must not drag the island.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_hover(cx.listener(move |this, over: &bool, _, cx| {
                let Some(pointed) = &mut this.models else { return };
                if *over {
                    *pointed = Some((column, at));
                } else if *pointed == Some((column, at)) {
                    *pointed = None;
                }
                cx.notify();
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                if let Some(pointed) = &mut this.models {
                    *pointed = None;
                }
                this.pick(action.clone(), window, cx)
            }))
            .into_any_element()
    }

    /// In the field of a key: shows it, or hides it again.
    pub fn eye(shown: bool, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> impl IntoElement {
        div()
            .id("eye")
            .size(px(28.))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .rounded(px(7.))
            .cursor_pointer()
            .hover(|s| s.bg(rgba(color::SECONDARY)))
            .child(svg().path(if shown { ICON_HIDE } else { ICON_SHOW }).size(px(15.)).text_color(rgb(color::MUTED_FG)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(on_click)
    }

    fn render_key(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.settings.as_ref().is_some_and(|s| s.key_shown);
        div()
            .px(px(4.))
            .pt(px(2.))
            .flex()
            .items_center()
            .gap(px(8.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(36.))
                    .px(px(4.))
                    .flex()
                    .items_center()
                    .rounded(px(10.))
                    .bg(rgba(color::WELL))
                    .border_1()
                    .border_color(rgba(color::BORDER))
                    .child(div().flex_1().min_w_0().child(Input::new(&self.key_input).appearance(false)))
                    .child(Self::eye(shown, cx.listener(move |this, _, window, cx| this.mask_key(shown, window, cx)))),
            )
            .child(
                // As tall as the field: they are one line.
                div()
                    .id("save-key")
                    .h(px(36.))
                    .px(px(14.))
                    .flex()
                    .flex_none()
                    .items_center()
                    .rounded(px(10.))
                    .bg(rgb(color::FOREGROUND))
                    .text_color(rgb(color::BACKGROUND))
                    .font_weight(FontWeight::MEDIUM)
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(0xffffff)))
                    .child(t!("key.save"))
                    .on_click(cx.listener(|this, _, window, cx| this.submit_key(window, cx))),
            )
    }

    /// The five bars of the brand mark, small.
    pub fn small_mark(fill: u32) -> impl IntoElement {
        div().flex().items_center().gap(px(1.5)).children(
            [3.0, 7.0, 11.0, 7.0, 3.0].map(move |height| div().w(px(2.)).h(px(height)).rounded_full().bg(rgb(fill))),
        )
    }

    /// The idle capsule at progress `p` (0 resting, 1 open). Every property
    /// derives from `p`, so expand, fold and interruptions all stay smooth.
    fn render_capsule(&self, p: f32, cx: &mut Context<Self>) -> AnyElement {
        let mark = 1.0 - slice(p, 0.0, 0.3);
        let mut shell = div()
            .relative()
            .w(px(lerp(REST_W, PILL_W, p)))
            .h(px(lerp(REST_H, PILL_H, p)))
            // Expanded and resting share a vertical centre: no jump.
            .mb(px(lerp((PILL_H - REST_H) / 2., 0., p)))
            .px(px(lerp(3., 5., p)))
            .flex()
            .items_center()
            .gap(px(lerp(0., 4., p)))
            .overflow_hidden()
            .rounded_full()
            .bg(self.tint(color::PILL))
            .child(self.glass(PILL_H / 2.))
            .border_1()
            .border_color(rgba(color::EDGE))
            .cursor_move()
            .on_mouse_down(MouseButton::Left, self.drag());

        if mark > 0.0 {
            // In colour while the microphone is open, even when nobody speaks.
            let fill = if self.meter.is_open() { color::ACCENT } else { color::MUTED_FG };
            shell = shell.child(
                div().absolute().inset_0().flex().items_center().justify_center().gap(px(3.)).opacity(mark).children(
                    [4.0, 8.0, 12.0, 8.0, 4.0]
                        .map(move |height| div().w(px(2.)).h(px(height)).rounded_full().bg(rgb(fill))),
                ),
            );
        }
        shell.children(self.bar_parts(p, cx)).into_any_element()
    }

    /// A question on the left, the settings on the right, and dictation in the
    /// middle: it is what the bar is for. The middle also tells the name and the
    /// shortcut of what the mouse is on, so they need no place of their own.
    fn bar_parts(&self, p: f32, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let sides = slice(p, 0.4, 1.0);
        let middle = slice(p, 0.2, 0.75);
        if middle <= 0.0 {
            return vec![];
        }
        let side = |id: &'static str, icon: &'static str, part: Part, cx: &mut Context<Self>| {
            let size = lerp(18., 34., sides);
            let open = part == Part::Settings && self.settings.is_some();
            div()
                .id(id)
                .size(px(size))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .opacity(sides)
                .cursor_pointer()
                .when(open, |s| s.bg(rgba(color::SECONDARY)))
                .hover(|s| s.bg(rgba(color::SECONDARY)))
                .child(svg().path(icon).size(px(16.)).text_color(rgb(if open || self.over == Some(part) {
                    color::FOREGROUND
                } else {
                    color::MUTED_FG
                })))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_hover(cx.listener(move |this, over: &bool, _, cx| this.point(part, *over, cx)))
        };
        let ask = side("ask", ICON_ASK, Part::Ask, cx)
            .on_click(cx.listener(|this, _, window, cx| this.start_typing(window, cx)));
        let settings = side("settings", ICON_SETTINGS, Part::Settings, cx)
            .on_click(cx.listener(|this, _, _, cx| this.open_settings(cx)));

        let keys = |shortcut: &Option<(HotKey, &'static [&'static str])>| {
            shortcut
                .as_ref()
                .map_or(String::new(), |(_, keys)| keys.iter().map(|key| i18n::key(key)).collect::<Vec<_>>().join(" "))
        };
        let (name, keys) = match self.over {
            Some(Part::Ask) => (t!("bar.ask"), keys(&self.ask)),
            Some(Part::Settings) => (t!("bar.settings"), String::new()),
            Some(Part::Dictate) => (t!("bar.dictate"), keys(&self.dictate)),
            None => (t!("bar.dictate"), String::new()),
        };
        // Always in sight: a text that leaves for another place must not surprise.
        let name = match &self.target {
            Some(agent) if !matches!(self.over, Some(Part::Ask | Part::Settings)) => {
                t!("send.dictate_to", name = agent.label())
            }
            _ => name.to_string(),
        };
        let keys = if self.target.is_some() && self.over == Some(Part::Dictate) { String::new() } else { keys };
        let about_dictation = !matches!(self.over, Some(Part::Ask | Part::Settings));
        let dictate = div()
            .id("dictate")
            .h(px(lerp(20., 34., middle)))
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(9.))
            .px(px(10.))
            .overflow_hidden()
            .whitespace_nowrap()
            .rounded_full()
            .opacity(middle)
            .cursor_pointer()
            .hover(|s| s.bg(rgba(color::SECONDARY)))
            .text_size(px(13.))
            .children(about_dictation.then(|| Self::mark(color::ACCENT)))
            .child(div().min_w_0().overflow_hidden().text_ellipsis().font_weight(FontWeight::MEDIUM).child(name))
            .when(!keys.is_empty(), |s| s.child(div().text_size(px(12.)).text_color(rgb(color::MUTED_FG)).child(keys)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_hover(cx.listener(|this, over: &bool, _, cx| this.point(Part::Dictate, *over, cx)))
            .on_click(cx.listener(|this, _, _, cx| this.dictate(cx)));
        vec![ask.into_any_element(), dictate.into_any_element(), settings.into_any_element()]
    }

    fn point(&mut self, part: Part, over: bool, cx: &mut Context<Self>) {
        if over {
            self.over = Some(part);
        } else if self.over == Some(part) {
            self.over = None;
        }
        cx.notify();
    }

    fn render_listening(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let dictation = self.mode == Some(Mode::Dictation);
        let middle = div().flex_1().min_w_0().flex().items_center().justify_center().gap(px(10.));
        let middle = if !self.meter.live() && !self.demo {
            // No bars before the sound: moving bars would say "speak now".
            middle.text_color(rgb(color::MUTED_FG)).child(t!("bar.starting"))
        } else if self.heard.is_empty() {
            middle.child(self.bars(if dictation { color::ACCENT } else { color::FOREGROUND }))
        } else {
            middle
                .child(self.live_mark())
                .child(div().min_w_0().overflow_hidden().whitespace_nowrap().child(tail(&self.heard, 38)))
        };
        self.pill(PILL_W)
            .child(Self::icon_button_sized("cancel", ICON_X, false, 34., cx.listener(|this, _, _, cx| this.cancel(cx))))
            .child(middle)
            .child(Self::icon_button_sized(
                "stop",
                ICON_STOP,
                false,
                34.,
                cx.listener(|this, _, _, cx| this.stop_listening(cx)),
            ))
    }

    /// Speech being transcribed, before there is a question to show.
    fn render_thinking(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let line = div().min_w_0().overflow_hidden().whitespace_nowrap();
        let line = if self.heard.is_empty() {
            line.child(self.shimmer(&match self.engine() {
                Some(name) => t!("bar.transcribing_by", name = name),
                None => t!("bar.transcribing").into(),
            }))
        } else {
            line.child(tail(&self.heard, 38))
        };
        self.pill(PILL_W)
            .child(Self::icon_button_sized("cancel", ICON_X, false, 34., cx.listener(|this, _, _, cx| this.cancel(cx))))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(10.))
                    .child(self.live_mark())
                    .child(line),
            )
            // As wide as the button on the left: the text stays in the middle.
            .child(div().w(px(34.)).flex_none())
    }

    /// The provider that turns the voice into text. `None` for our own server.
    fn engine(&self) -> Option<&'static str> {
        match self.voice.cloud() {
            _ if self.mode.is_none() => Some("Windows"),
            Some(cloud) => Some(cloud.provider.name),
            None => None,
        }
    }

    fn render_typing(&self, cx: &mut Context<Self>) -> impl IntoElement {
        self.pill(440.)
            .child(Self::icon_button("cancel", ICON_X, false, cx.listener(|this, _, _, cx| this.close(cx))))
            .child(div().flex_1().child(Input::new(&self.input).appearance(false)))
            .child(self.main_button(32., cx))
    }

    /// The round button: send what is typed, stop what is running, or speak.
    fn main_button(&self, size: f32, cx: &mut Context<Self>) -> AnyElement {
        let typed = !self.input.read(cx).value().trim().is_empty();
        match self.shown() {
            Phase::Listening => Self::icon_button_sized(
                "stop",
                ICON_STOP,
                true,
                size,
                cx.listener(|this, _, _, cx| this.stop_listening(cx)),
            )
            .into_any_element(),
            Phase::Thinking => Self::icon_button_sized(
                "stop-answer",
                ICON_STOP,
                true,
                size,
                cx.listener(|this, _, window, cx| this.stop_answer(window, cx)),
            )
            .into_any_element(),
            _ if typed => Self::icon_button_sized(
                "send",
                ICON_SEND,
                true,
                size,
                cx.listener(|this, _, window, cx| this.submit(window, cx)),
            )
            .into_any_element(),
            _ => Self::icon_button_sized(
                "mic",
                ICON_MIC,
                true,
                size,
                cx.listener(|this, _, _, cx| this.start_listening(cx)),
            )
            .into_any_element(),
        }
    }

    /// The brand mark in motion: something is being worked on.
    fn live_mark(&self) -> impl IntoElement {
        Self::moving_mark(self.frame as f32 * 0.24)
    }

    pub fn moving_mark(t: f32) -> impl IntoElement {
        div().flex().flex_none().items_center().gap(px(2.)).h(px(14.)).children((0..5).map(move |i| {
            let wave = 0.5 + 0.5 * (t - i as f32 * 0.9).sin();
            div().w(px(2.)).h(px(4. + 9. * wave)).rounded_full().bg(rgb(color::ACCENT))
        }))
    }

    /// A label with a glint of accent sweeping across it.
    fn shimmer(&self, label: &str) -> impl IntoElement {
        let (base, glint) = (rgb(color::MUTED_FG), rgb(color::ACCENT));
        let count = label.chars().count() as f32;
        // The glint leaves the label for a moment between two sweeps.
        let head = (self.frame as f32 * 0.55) % (count + 14.0) - 4.0;
        let runs: Vec<_> = label
            .char_indices()
            .enumerate()
            .map(|(i, (at, c))| {
                let near = (1.0 - (i as f32 - head).abs() / 4.0).max(0.0);
                let mix = Rgba {
                    r: lerp(base.r, glint.r, near),
                    g: lerp(base.g, glint.g, near),
                    b: lerp(base.b, glint.b, near),
                    a: 1.0,
                };
                (at..at + c.len_utf8(), HighlightStyle { color: Some(mix.into()), ..Default::default() })
            })
            .collect();
        StyledText::new(label.to_string()).with_highlights(runs)
    }

    /// Text in `text_color` where `code` between backticks is shown as a chip.
    pub fn rich(text: &str, text_color: u32) -> StyledText {
        let parts: Vec<&str> = text.split('`').collect();
        if parts.len() % 2 == 0 {
            return StyledText::new(text.to_string()); // unbalanced: leave as is
        }
        let (mut out, mut runs) = (String::new(), Vec::new());
        for (i, part) in parts.iter().enumerate().filter(|(_, part)| !part.is_empty()) {
            let code = i % 2 == 1;
            let piece = if code { format!("\u{2009}{part}\u{2009}") } else { part.to_string() };
            runs.push(TextRun {
                len: piece.len(),
                font: font(if code { CODE_FONT } else { UI_FONT }),
                color: rgb(if code { color::FOREGROUND } else { text_color }).into(),
                background_color: code.then(|| rgba(color::SECONDARY).into()),
                underline: None,
                strikethrough: None,
            });
            out.push_str(&piece);
        }
        StyledText::new(out).with_runs(runs)
    }

    /// A question, as a bubble on the right.
    fn bubble(question: &str) -> Div {
        div().flex().justify_end().child(
            div()
                .max_w(px(350.))
                .px(px(13.))
                .py(px(8.))
                .rounded(px(12.))
                .bg(rgba(color::BUBBLE))
                .text_size(px(13.))
                .line_height(px(19.))
                .child(question.to_string()),
        )
    }

    pub fn text_button(
        id: impl Into<ElementId>,
        label: &'static str,
        filled: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        let (bg, fg, hover) = if filled {
            (0xe9e9efff, color::BACKGROUND, 0xffffffff)
        } else {
            (color::SECONDARY, color::FOREGROUND, 0xffffff2b)
        };
        div()
            .id(id)
            .px(px(11.))
            .h(px(27.))
            .flex()
            .flex_none()
            .items_center()
            .rounded(px(8.))
            .bg(rgba(bg))
            .text_size(px(12.))
            .text_color(rgb(fg))
            .cursor_pointer()
            .hover(move |s| s.bg(rgba(hover)))
            .child(label)
            .on_click(on_click)
    }

    fn render_reply(&self, i: usize, reply: &Reply) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(div().text_size(px(14.)).line_height(px(22.)).child(answer::view(
                &format!("bar-{i}"),
                &reply.text,
                PANEL_W - 38.,
            )))
            .children((!reply.sources.is_empty()).then(|| {
                div().flex().flex_wrap().gap(px(6.)).children(reply.sources.iter().take(6).enumerate().map(
                    |(j, source)| {
                        let url = source.url.clone();
                        div()
                            .id(ElementId::Name(format!("src-{i}-{j}").into()))
                            .max_w(px(210.))
                            .px(px(9.))
                            .h(px(24.))
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .rounded_full()
                            .bg(rgba(color::RAISED))
                            .text_size(px(11.))
                            .text_color(rgb(color::MUTED_FG))
                            .cursor_pointer()
                            .hover(|s| s.bg(rgba(color::SECONDARY)).text_color(rgb(color::FOREGROUND)))
                            .child(svg().path(ICON_GLOBE).flex_none().size(px(11.)).text_color(rgb(color::ACCENT)))
                            .child(
                                div()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .child(source.title.clone()),
                            )
                            .on_click(move |_, _, cx| cx.open_url(&url))
                    },
                ))
            }))
            .into_any_element()
    }

    fn reply_buttons(&self, reply: &Reply, cx: &mut Context<Self>) -> impl IntoElement {
        let button = |id: &'static str, icon: &'static str, label: String, strong: bool| {
            div()
                .id(id)
                .h(px(28.))
                .px(px(11.))
                .flex()
                .items_center()
                .gap(px(7.))
                .rounded_full()
                .text_size(px(12.))
                .cursor_pointer()
                .when(strong, |s| s.bg(rgba(0x169ad83a)))
                .when(!strong, |s| s.text_color(rgb(color::MUTED_FG)))
                .hover(move |s| s.bg(rgba(if strong { 0x169ad85c } else { color::SECONDARY })))
                .child(svg().path(icon).flex_none().size(px(13.)).text_color(rgb(if strong {
                    color::ACCENT
                } else {
                    color::MUTED_FG
                })))
                .child(div().max_w(px(260.)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(label))
        };
        let (written, copied) = (reply.text.clone(), reply.text.clone());
        let copy = if self.copied { t!("diagnostic.copied") } else { t!("talk.copy") };
        div()
            .flex()
            .gap(px(4.))
            .children(self.writes_in().map(|name| {
                button("hand-over", ICON_PASTE, t!("talk.paste_in", name = name), true)
                    .on_click(cx.listener(move |this, _, _, cx| this.hand_over(written.clone(), cx)))
            }))
            .child(button("copy-reply", ICON_COPY, copy.into(), false).on_click(cx.listener(move |this, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                this.copied = true;
                cx.notify();
            })))
    }

    fn render_failure(&self, i: usize, failure: &Failure, cx: &mut Context<Self>) -> AnyElement {
        let last = i + 1 == self.turns.len() && self.pending.is_none();
        div()
            .p(px(14.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .rounded(px(14.))
            .bg(rgba(color::RAISED))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(13.))
                    .child(svg().path(ICON_ALERT).flex_none().size(px(15.)).text_color(rgb(color::WARNING)))
                    .child(failure.title),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .line_height(px(19.))
                    .text_color(rgb(color::MUTED_FG))
                    .child(Self::rich(&failure.text, color::MUTED_FG)),
            )
            .children(failure.command.map(|command| {
                div()
                    .px(px(11.))
                    .py(px(8.))
                    .rounded(px(9.))
                    .bg(rgba(color::WELL))
                    .font_family(CODE_FONT)
                    .text_size(px(12.))
                    .line_height(px(18.))
                    .child(command)
            }))
            .children(last.then(|| {
                div()
                    .flex()
                    .gap(px(8.))
                    .children(failure.command.map(|command| {
                        Self::text_button(
                            "copy-command",
                            if self.copied { t!("answer.copied") } else { t!("answer.copy_command") },
                            true,
                            cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(command.into()));
                                this.copied = true;
                                cx.notify();
                            }),
                        )
                    }))
                    .child(Self::text_button(
                        "retry",
                        t!("answer.retry"),
                        failure.command.is_none(),
                        cx.listener(|this, _, window, cx| this.retry(window, cx)),
                    ))
            }))
            .into_any_element()
    }

    /// The floating input: what you say or type on top, controls underneath.
    fn render_composer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let line = div().h(px(34.)).px(px(6.)).flex().items_center().gap(px(10.)).text_size(px(13.));
        let line = match self.shown() {
            Phase::Listening => line
                .child(div().size(px(8.)).flex_none().rounded_full().bg(rgb(color::DESTRUCTIVE)))
                .child(self.bars(color::FOREGROUND))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_color(rgb(if self.heard.is_empty() { color::MUTED_FG } else { color::FOREGROUND }))
                        .child(match self.heard.as_str() {
                            "" if self.meter.live() => t!("bar.listening").to_string(),
                            "" => t!("bar.starting").to_string(),
                            heard => heard.to_string(),
                        }),
                ),
            Phase::Thinking => {
                line.px(px(8.)).text_color(rgb(color::MUTED_FG)).child(Self::kbd("Échap")).child(t!("bar.to_cancel"))
            }
            _ => line.px(px(0.)).child(div().flex_1().child(Input::new(&self.input).appearance(false))),
        };
        let asking = self.asking();
        let web = asking.web;
        let chip = |id: &'static str| {
            div()
                .id(id)
                .px(px(10.))
                .h(px(26.))
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded_full()
                .border_1()
                .cursor_pointer()
                .hover(|s| s.bg(rgba(color::SECONDARY)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        };
        div()
            .p(px(8.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .rounded(px(16.))
            .bg(rgba(color::RAISED))
            .border_1()
            .border_color(rgba(color::BORDER))
            .child(line)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .pl(px(2.))
                    .text_size(px(11.5))
                    .child(
                        chip("model")
                            .border_color(rgba(color::BORDER))
                            .when(self.models.is_some(), |s| s.bg(rgba(color::SECONDARY)))
                            .child(match asking.who {
                                Some(_) if !asking.model_name().is_empty() => asking.model_name(),
                                Some(at) => ASSISTANTS[at].name(),
                                None => t!("assistant.who").to_string(),
                            })
                            .child(div().text_color(rgb(color::MUTED_FG)).child(asking.effort_name()))
                            // It is paid for: never out of sight.
                            .children((!asking.speed.is_empty()).then(|| {
                                svg().path(ICON_FAST).flex_none().size(px(12.)).text_color(rgb(color::WARNING))
                            }))
                            .child(svg().path(ICON_OPEN).size(px(12.)).text_color(rgb(color::MUTED_FG)))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings = None;
                                this.models = if this.models.is_some() { None } else { Some(None) };
                                if this.models.is_some() {
                                    this.look_for_assistants(cx);
                                }
                                cx.notify();
                            })),
                    )
                    .children(asking.can_search().then(|| {
                        chip("web")
                            .border_color(rgba(if asking.web { color::BORDER } else { 0 }))
                            .text_color(rgb(if asking.web { color::FOREGROUND } else { color::MUTED_FG }))
                            .child(svg().path(ICON_GLOBE).size(px(12.)).text_color(rgb(if asking.web {
                                color::ACCENT
                            } else {
                                color::MUTED_FG
                            })))
                            .child(if asking.web { div().child("Web") } else { div().line_through().child("Web") })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.set_web(!web);
                                cx.notify();
                            }))
                    }))
                    .child(div().flex_1())
                    .child(self.main_button(30., cx)),
            )
    }

    fn render_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let turns: Vec<_> = self
            .turns
            .iter()
            .enumerate()
            .map(|(i, turn)| {
                let body = match &turn.reply {
                    Ok(reply) if i + 1 == self.turns.len() && self.pending.is_none() => div()
                        .flex()
                        .flex_col()
                        .gap(px(14.))
                        .child(self.render_reply(i, reply))
                        .child(self.reply_buttons(reply, cx))
                        .into_any_element(),
                    Ok(reply) => self.render_reply(i, reply),
                    Err(failure) => self.render_failure(i, failure, cx),
                };
                div().flex().flex_col().flex_none().gap(px(14.)).child(Self::bubble(&turn.question)).child(body)
            })
            .collect();

        let status = (self.shown() == Phase::Thinking).then(|| {
            let seconds = journal::seconds(self.asked_at.elapsed());
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(12.))
                .pb(px(8.))
                .text_size(px(12.))
                .text_color(rgb(color::MUTED_FG))
                .child(self.live_mark())
                .children(self.pending.is_some().then(|| div().min_w(px(34.)).child(seconds)))
                .child(div().w(px(1.)).h(px(12.)).bg(rgba(color::BORDER)))
                .child(self.shimmer(if self.pending.is_some() { t!("bar.answering") } else { t!("bar.transcribing") }))
        });

        let middle = match &self.settings {
            Some(settings) => self.render_menu(settings, cx).pb(px(10.)).into_any_element(),
            None => div()
                .id("turns")
                .track_scroll(&self.scroll)
                .min_h_0()
                .overflow_y_scroll()
                .px(px(18.))
                .pt(px(4.))
                .pb(px(20.))
                .flex()
                .flex_col()
                .gap(px(22.))
                .children(turns)
                .children(self.pending.as_deref().map(|q| Self::bubble(q).flex_none()))
                .into_any_element(),
        };

        let measured = self.panel_h.clone();
        div()
            .relative()
            .w(px(PANEL_W))
            .max_h(px(PANEL_MAX_H))
            .flex()
            .flex_col()
            .rounded(px(PANEL_RADIUS))
            .bg(linear_gradient(
                180.,
                linear_color_stop(self.tint(color::PANEL_TOP), 0.),
                linear_color_stop(self.tint(color::PANEL), 1.),
            ))
            .child(self.glass(PANEL_RADIUS))
            .border_1()
            .border_color(rgba(color::EDGE))
            .text_color(rgb(color::FOREGROUND))
            // Tells the window how tall the panel really is.
            .child(
                canvas(move |bounds, _, _| measured.set(f32::from(bounds.size.height) + 2.), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .pl(px(18.))
                    .pr(px(10.))
                    .h(px(44.))
                    .cursor_move()
                    .on_mouse_down(MouseButton::Left, self.drag())
                    .text_size(px(12.))
                    .text_color(rgb(color::MUTED_FG))
                    .child(Self::mark(color::MUTED_FG))
                    .child("Murmure")
                    .child(div().flex_1())
                    // While an answer is on its way, it is expected here.
                    .children((self.phase != Phase::Thinking && self.turns.iter().any(|turn| turn.reply.is_ok())).then(
                        || {
                            Self::icon_button_sized(
                                "to-window",
                                ICON_WINDOW,
                                false,
                                28.,
                                cx.listener(|this, _, _, cx| {
                                    let talk = this.talk.clone();
                                    this.open_window(Page::Talk, Some(talk), cx);
                                    // It goes on there. Here, the next question starts another one.
                                    this.close(cx);
                                }),
                            )
                        },
                    ))
                    .child(Self::icon_button_sized(
                        "settings",
                        ICON_SETTINGS,
                        false,
                        28.,
                        cx.listener(|this, _, _, cx| this.open_settings(cx)),
                    ))
                    .child(Self::icon_button_sized(
                        "close",
                        ICON_X,
                        false,
                        28.,
                        cx.listener(|this, _, _, cx| this.close(cx)),
                    )),
            )
            .child(middle)
            .child(
                div()
                    .flex_none()
                    .px(px(10.))
                    .pb(px(10.))
                    .children(self.render_notice(cx).map(|notice| div().pb(px(8.)).child(notice)))
                    .children(status)
                    .children(self.models.map(|pointed| self.render_models(pointed, cx)))
                    .child(self.render_composer(cx)),
            )
            .with_animation(
                "panel-in",
                Animation::new(Duration::from_millis(220)).with_easing(ease_out_quint()),
                |panel, t| panel.opacity(t).top(px(10. * (1. - t))),
            )
    }
}

impl Render for Island {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Animate at the display's frame rate while the capsule moves.
        if self.motion.is_some_and(|m| !m.done()) {
            window.request_animation_frame();
        }
        let content: AnyElement = if self.panel_open() {
            self.render_panel(cx).into_any_element()
        } else {
            match self.shown() {
                Phase::Idle => self.render_idle(cx),
                Phase::Listening => self.render_listening(cx).into_any_element(),
                Phase::Thinking => self.render_thinking(cx).into_any_element(),
                Phase::Typing => self.render_typing(cx).into_any_element(),
            }
        };
        div()
            .track_focus(&self.focus)
            .font_family(UI_FONT)
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_end()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    if this.leave_settings(window, cx) {
                        // One step back at a time.
                    } else if this.pending.is_some() {
                        this.stop_answer(window, cx);
                    } else {
                        this.cancel(cx);
                    }
                }
            }))
            .child(content)
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's own `test` attribute would come along.
    use super::{Duration, Instant, Notice, no_microphone, short_name, tail};

    #[test]
    fn notices_leave_after_reading_time() {
        let mut notice = Notice::text("Je n'ai rien entendu.");
        assert_eq!(notice.opacity(), 1.0);
        assert!((4..=5).contains(&notice.left().as_secs()));
        assert!(no_microphone().left() > Duration::from_secs(10));
        notice.since = Instant::now() - Duration::from_secs(5);
        assert!(notice.left().is_zero());
        assert_eq!(notice.opacity(), 0.0);
    }

    #[test]
    fn microphones_have_short_names() {
        assert_eq!(short_name("Casque (AirPods Pro de kevin - Find My)"), "AirPods Pro de kevin");
        assert_eq!(short_name("Microphone (2- Elgato Wave Go)"), "Elgato Wave Go");
        assert_eq!(short_name("Entrée ligne"), "Entrée ligne");
    }

    #[test]
    fn long_speech_shows_its_end() {
        assert_eq!(tail("Bonjour Chloé", 24), "Bonjour Chloé");
        assert_eq!(tail("on déploie demain matin avec Chloé", 18), "…matin avec Chloé");
        assert_eq!(tail("anticonstitutionnellement", 5), "…ement");
    }
}
