//! The floating island: a small pill at the bottom of the screen that grows
//! into a voice bar while listening and into a card when the agent answers.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::agent::{self, ASSISTANTS, Asking, State};
use crate::audio::{self, Kind, Meter, Microphone};
use crate::brief::{self, Brief, Recipient};
use crate::brief_for::{self, Facts, Reader};
use crate::cloud::{Cloud, PROVIDERS};
use crate::config::{self, Config};
use crate::cue;
use crate::glass::Glass;
use crate::hands;
use crate::history;
use crate::i18n;
use crate::journal;
use crate::keys;
use crate::mouse::{self, Mouse};
use crate::orca::{self, Agent};
use crate::order::{self, Driving};
use crate::paste;
use crate::place::{self, Folders, Place};
use crate::places;
use crate::speech::{self, Speech};
use crate::t;
use crate::tray::{Tray, Wish};
use crate::update;
use crate::voice::{self, Mode, Voice};
use crate::win::{Edge, Hwnd};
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
    /// Apple's blue, only for an update. White text is readable on the first one.
    pub const UPDATE: u32 = 0x0071e3;
    pub const UPDATE_OVER: u32 = 0x0077ed;
    /// On the dark bar.
    pub const UPDATE_DOT: u32 = 0x0a84ff;
    /// Around the island, so that it shows on a black screen (RGBA).
    pub const RIM: u32 = 0xffffff17;
    /// The pill at the bottom of the screen (RGBA).
    pub const PILL_SOLID: u32 = 0x0b0b0ff2;
}

const UI_FONT: &str = "Segoe UI Variable Text";
pub const CODE_FONT: &str = "Cascadia Mono";

const BAR_COUNT: usize = 24;

/// ~1.5 s: the mouse is often outside the capsule when a wider bar closes.
const LINGER_TICKS: u8 = 45;

/// Idle capsule, resting and expanded (logical pixels), and its timings.
const REST_W: f32 = 72.0;
const REST_H: f32 = 26.0;
const PILL_W: f32 = 400.0;
/// The menu the bar grows into: its lines, and the sentence under a list.
const MENU_ROW_H: f32 = 36.0;
const MENU_SAYS_H: f32 = 64.0;
/// The heading over the agents of Orca.
const MENU_GROUP_H: f32 = 26.0;
const MENU_PAD: f32 = 6.0;
/// Microphones shown besides « Automatique ».
const MAX_MICROPHONES: usize = 4;
/// Agents of Orca in the menu: what fits in the window.
const MAX_AGENTS: usize = 9;
/// In `config.toml`, the choice of our own server.
const SERVER: &str = "serveur";
const PILL_H: f32 = 44.0;

/// Welded to an edge, after CodeNotch: at rest, a tab as thin as it can be while its
/// mark still reads; then a black shape that grows out of the edge, whose corners flare
/// where it meets it.
const TAB_W: f32 = 96.0;
const TAB_H: f32 = 13.0;
const FLARE: f32 = 14.0;
/// The mouse often crosses the edge of the screen: it opens for one that stays.
const DWELL_TICKS: u8 = 4;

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
const ICON_ASK: &str = "icons/message-circle.svg";
const ICON_BACK: &str = "icons/chevron-left.svg";
const ICON_MORE: &str = "icons/chevron-right.svg";
const ICON_UPDATE: &str = "icons/cloud-download.svg";
const ICON_SETTINGS: &str = "icons/settings-2.svg";
const ICON_EDIT: &str = "icons/pencil.svg";
const ICON_SHOW: &str = "icons/eye.svg";
const ICON_HIDE: &str = "icons/eye-off.svg";
pub const ICON_X: &str = "icons/x.svg";
const ICON_STOP: &str = "icons/square.svg";
pub const ICON_GLOBE: &str = "icons/globe.svg";
pub const ICON_SEND: &str = "icons/arrow-up.svg";
pub const ICON_ALERT: &str = "icons/circle-alert.svg";
pub const ICON_FAST: &str = "icons/zap.svg";
pub const ICON_COPY: &str = "icons/copy.svg";
pub const ICON_PASTE: &str = "icons/corner-down-left.svg";

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Idle,
    Listening,
    Thinking,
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
    /// An empty name lets Notchvox choose.
    Microphone(String),
    Provider(usize),
    EnterKey(usize),
    Server,
    /// Who answers the questions, of `ASSISTANTS`. `None` lets Notchvox choose.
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
    /// Where the bar lives: see `Config::bar`.
    Bar(&'static str),
    /// The model a prepared task is written for.
    BriefFor(&'static Reader),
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
    /// Lets the order do what it asked about.
    Agree,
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

/// « Casque (AirPods Pro de Camille - Find My) » is « AirPods Pro de Camille ».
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

/// The shape of an island of that size welded to an edge, and the line around it. The
/// flares are outside `bounds`. Drawn for the top, and turned over for the bottom.
fn welded_outline(bounds: Bounds<Pixels>, radius: f32, edge: Edge) -> (Option<Path>, Option<Path>) {
    /// Where the handles of a curve go to make a quarter of a circle.
    const ROUND: f32 = 0.5523;
    let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let r = radius.min(h / 2.).min(w / 2.);
    let flare = FLARE.min(h - r).max(0.);
    let at = |x: f32, y: f32| {
        let y = if edge == Edge::Top { y } else { h - y };
        bounds.origin + point(px(x), px(y))
    };
    let (near, k) = (flare * (1. - ROUND), r * (1. - ROUND));
    let mut fill = PathBuilder::fill();
    fill.move_to(at(-flare, 0.));
    fill.cubic_bezier_to(at(0., flare), at(-near, 0.), at(0., near));
    fill.line_to(at(0., h - r));
    fill.cubic_bezier_to(at(r, h), at(0., h - k), at(k, h));
    fill.line_to(at(w - r, h));
    fill.cubic_bezier_to(at(w, h - r), at(w - k, h), at(w, h - k));
    fill.line_to(at(w, flare));
    fill.cubic_bezier_to(at(w + flare, 0.), at(w, near), at(w + near, 0.));
    fill.close();
    // The rim only follows the sides and the bottom: along the flares it drew a seam
    // against the edge of the screen. Half a pixel inside, on whole pixels: a line
    // across two pixels looked grey and soft.
    let (i, ri) = (0.5, r - 0.5);
    let ki = ri * (1. - ROUND);
    let mut rim = PathBuilder::stroke(px(1.));
    rim.move_to(at(i, flare));
    rim.line_to(at(i, h - r));
    rim.cubic_bezier_to(at(r, h - i), at(i, h - r + ki), at(r - ki, h - i));
    rim.line_to(at(w - r, h - i));
    rim.cubic_bezier_to(at(w - i, h - r), at(w - r + ki, h - i), at(w - i, h - r + ki));
    rim.line_to(at(w - i, flare));
    (fill.build().ok(), rim.build().ok())
}

/// What the bar says of where a dictation goes: the agent, a terminal where Enter
/// would run it, or the app. `None` when it cannot tell.
fn destination(place: Place, agent: Option<&str>, app: Option<String>) -> Option<String> {
    match place {
        Place::Agent => Some(match agent {
            Some("claude") => "Claude Code".into(),
            Some("codex") => "Codex".into(),
            Some("grok") => "Grok".into(),
            Some("opencode") => "OpenCode".into(),
            _ => t!("going.agent").into(),
        }),
        Place::Shell => Some(t!("going.shell").into()),
        Place::App => app,
    }
}

/// What a shortcut starts.
#[derive(Clone, Copy, PartialEq)]
enum Press {
    Dictate,
    Ask,
    Prepare,
    /// Also the yes to what an order asks.
    Order,
}

/// A task is being said: who it is for, and where they work, found meanwhile.
struct Preparing {
    to: Recipient,
    folders: JoinHandle<Folders>,
}

type Shortcut = (Modifiers, Code, &'static [&'static str]);

/// The first one that no other program has, now ours.
fn first_free(manager: &GlobalHotKeyManager, candidates: &[Shortcut]) -> Option<(HotKey, &'static [&'static str])> {
    candidates.iter().find_map(|(mods, code, label)| {
        let hotkey = HotKey::new(Some(*mods), *code);
        manager.register(hotkey).is_ok().then_some((hotkey, *label))
    })
}

fn order_keys() -> [Shortcut; 2] {
    [
        (Modifiers::CONTROL | Modifiers::ALT, Code::KeyK, &["Ctrl", "Alt", "K"]),
        (Modifiers::CONTROL | Modifiers::SHIFT, Code::F12, &["Ctrl", "Maj", "F12"]),
    ]
}

/// A shortcut released sooner than this was tapped, not held.
const TAP: Duration = Duration::from_millis(400);

pub struct Island {
    phase: Phase,
    hovered: bool,
    /// Live transcript while listening.
    heard: String,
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
    /// The ordinary window, while it is open.
    control: Option<(AnyWindowHandle, WeakEntity<Control>)>,
    /// The recording is for the window, which shows it in place of the bar.
    to_window: bool,
    said: Option<Said>,
    /// What is said is a task to prepare, not a question.
    preparing: Option<Preparing>,
    /// The order being carried out.
    driving: Option<Driving>,
    /// The last task prepared.
    brief: Option<Brief>,
    /// Of the searches.
    briefs: u64,
    /// The sound of the question, for its trace.
    spoken: Vec<f32>,
    /// Masked, and apart from the question: a key must never be sent as one.
    key_input: Entity<InputState>,
    levels: VecDeque<f32>,
    focus: FocusHandle,
    meter: Meter,
    /// Windows' own recognizer, for questions when our server is away.
    speech: Speech,
    voice: Voice,
    /// What the voice server is listening for; `None` when Windows listens.
    mode: Option<Mode>,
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
    /// Ticks it has spent on the resting tab.
    dwell_ticks: u8,
    /// A film or a game fills the screen: the bar is not there until it is used.
    away: bool,
    /// Ticks the capsule still stays open without the mouse, after a bar closed.
    linger_ticks: u8,
    /// Expand / fold of the idle capsule in progress, if any.
    motion: Option<HoverMotion>,
    /// Animation clock, in ticks.
    frame: u32,
    /// Every tick, whatever happens.
    frame_of_rest: u32,
    dictate: Option<(HotKey, &'static [&'static str])>,
    ask: Option<(HotKey, &'static [&'static str])>,
    prepare: Option<(HotKey, &'static [&'static str])>,
    order: Option<(HotKey, &'static [&'static str])>,
    paste_last: Option<(HotKey, &'static [&'static str])>,
    /// Escape cancels, but only while something is recorded: other apps keep it.
    escape: Option<HotKey>,
    hotkeys: Option<GlobalHotKeyManager>,
    /// The last dictation written, to write it again. In memory only.
    last_written: Option<String>,
    /// The sound that says the microphone listens was played.
    pinged: bool,
    /// Where the dictation will land, told while the user speaks. Found on another
    /// thread: a terminal takes a moment to read.
    going: Arc<Mutex<Option<String>>>,
    /// The update, as it was last drawn.
    update: update::State,
}

impl Island {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        // First: everything below speaks the language of the settings.
        let (config, problem) = Config::load();
        i18n::choose(&config.interface);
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
        let hotkeys = GlobalHotKeyManager::new().map_err(|err| journal::note(t!("journal.no_hotkeys", error = err))).ok();
        let first_free = |candidates: &[Shortcut]| first_free(hotkeys.as_ref()?, candidates);
        let paste_last: [Shortcut; 2] = [
            (Modifiers::ALT | Modifiers::SHIFT, Code::KeyZ, &["Alt", "Maj", "Z"]),
            (Modifiers::CONTROL | Modifiers::ALT, Code::KeyV, &["Ctrl", "Alt", "V"]),
        ];
        let prepare: [Shortcut; 2] = [
            (Modifiers::CONTROL | Modifiers::ALT, Code::KeyP, &["Ctrl", "Alt", "P"]),
            (Modifiers::CONTROL | Modifiers::SHIFT, Code::F11, &["Ctrl", "Maj", "F11"]),
        ];
        let (dictate, ask, paste_last) = (first_free(&dictate), first_free(&ask), first_free(&paste_last));
        let prepare = first_free(&prepare);
        let order = config.takes_orders().then(|| first_free(&order_keys())).flatten();
        if order.is_some() {
            std::thread::spawn(hands::find_apps);
        }
        if dictate.is_none() {
            journal::note(t!("journal.no_free_shortcut"));
        }

        let tooltip =
            dictate.map_or("Notchvox".to_string(), |(_, keys)| t!("tray.tooltip", keys = keys.join(" + ")));
        let tray = Tray::new(&tooltip).map_err(|err| journal::note(t!("tray.unavailable", error = err))).ok();

        let hwnd = Hwnd::from_window(window);
        if let Some(h) = hwnd {
            h.make_tool_window();
        }
        let glass = hwnd.and_then(|h| {
            Glass::new(h.hwnd())
                .map_err(|err| journal::note(t!("journal.no_glass", error = err)))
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

        let language = std::env::var("NOTCHVOX_LANG").unwrap_or_else(|_| "fr-FR".into());
        let mut island = Self {
            phase: Phase::Idle,
            hovered: false,
            heard: String::new(),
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
            control: None,
            to_window: false,
            said: None,
            preparing: None,
            driving: None,
            brief: None,
            briefs: 0,
            spoken: Vec::new(),
            key_input,
            levels: VecDeque::from(vec![0.0; BAR_COUNT]),
            focus: cx.focus_handle(),
            meter: Meter::new(&config),
            speech: Speech::spawn(language),
            voice: Voice::new(config),
            mode: None,
            pressed: None,
            hwnd,
            glass,
            placed: None,
            refresh_frames: 0,
            leave_ticks: 0,
            dwell_ticks: 0,
            away: false,
            linger_ticks: 0,
            motion: None,
            frame: 0,
            frame_of_rest: 0,
            dictate,
            ask,
            prepare,
            order,
            paste_last,
            escape: None,
            hotkeys,
            last_written: None,
            pinged: false,
            going: Arc::default(),
            update: update::State::Nothing,
        };
        if let Some(outcome) = update::just_done() {
            island.notice.get_or_insert(Notice::text(outcome));
        }
        island.apply_demo();
        island.look_for_assistants(cx);
        if orca::installed() {
            island.look_for_agents(cx);
        }
        match std::env::var("NOTCHVOX_DEMO").as_deref() {
            Ok("window" | "window-wide" | "window-privacy" | "window-keys") => island.open_window(Page::Settings, None, cx),
            Ok("window-assistant") => island.open_window(Page::Settings, None, cx),
            Ok(demo) if demo.starts_with("update") && !matches!(demo, "update-bar" | "update-menu") => {
                island.open_window(Page::Talk, None, cx);
            }
            Ok("welcome") => island.open_window(Page::Welcome, None, cx),
            // A real search in the folder it is started from, as if the task had just been said.
            Ok("brief-real") => {
                let folder = std::env::current_dir().ok();
                let folders = Folders { all: folder.clone().into_iter().collect(), sure: folder, agent: None };
                let folders = std::thread::spawn(move || folders);
                let task = "Je veux pouvoir changer le raccourci de dictée dans les réglages".to_string();
                island.heard_task(task, Preparing { to: Recipient::default(), folders }, cx);
            }
            Ok(demo) if demo.starts_with("brief") => island.open_window(Page::Brief, None, cx),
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
        if std::env::var_os("NOTCHVOX_DEBUG").is_some() {
            journal::keep_sound(true);
            island.open_window(Page::Diagnostic, None, cx);
        } else if !island.demo && !places::read().welcomed {
            // Once: closed without a word, it stays in Réglages.
            places::change(|places| places.welcomed = true);
            island.open_window(Page::Welcome, None, cx);
        }
        island
    }

    /// `NOTCHVOX_DEMO=hover|menu|listening|transcribing|silence|settings|key|window|talk|brief|order|diagnostic` opens the island in that
    /// state with sample content, to check the design without speaking.
    fn apply_demo(&mut self) {
        let Ok(demo) = std::env::var("NOTCHVOX_DEMO") else { return };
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
            "order" => {
                let what = t!("order.click", name = "Envoyer");
                self.notice = Some(self.question_of_order(&what));
            }
            "listening" => {
                self.phase = Phase::Listening;
                self.mode = Some(Mode::Dictation);
                if let Ok(mut going) = self.going.lock() {
                    *going = Some("Claude Code".into());
                }
                self.heard = "Quel temps fera-t-il demain à Lyon".into();
                self.levels = (0..BAR_COUNT).map(|i| (i as f32 * 0.7).sin().abs() * 0.8).collect();
            }
            "transcribing" => {
                self.phase = Phase::Thinking;
                self.heard = "Quel temps fera-t-il demain à Lyon et est-ce qu'il faut un manteau".into();
            }
            "settings" => {
                let microphone = |name: &str, kind, default| Microphone { name: name.into(), kind, default };
                self.settings = Some(Settings::new(
                    vec![
                        microphone("Casque (AirPods Pro de Camille - Find My)", Kind::Wireless, true),
                        microphone("Microphone (Elgato Wave Go)", Kind::Usb, false),
                    ],
                    [false, false, true],
                ));
                // No mouse to keep it open.
                self.hovered = true;
                self.linger_ticks = u8::MAX;
            }
            "key" => {
                self.settings = Some(Settings::new(vec![], [false; PROVIDERS.len()]));
                if let Some(settings) = &mut self.settings {
                    settings.entering = Some(0);
                }
            }
            "brief" | "brief-wide" | "brief-where" | "brief-looking" => {
                let to = Recipient { app: self.hwnd.map(|own| (own, "Windows Terminal".into())), agent: None };
                let reader = brief_for::reader(&self.voice.config().brief_for, None);
                let mut brief =
                    Brief::new("Je veux pouvoir changer le raccourci de dictée dans les réglages".into(), to, reader, 1);
                let folders = [r"C:\lab\notchvox", r"C:\lab\site"].map(PathBuf::from).to_vec();
                brief.found(Folders { sure: None, all: folders.clone(), agent: None });
                if demo != "brief-where" {
                    brief.search(folders[0].clone(), 2);
                }
                if matches!(demo.as_str(), "brief" | "brief-wide") {
                    let text = "Goal: choose the dictation shortcut from the settings.\nWhere:\n- `src/island.rs` \
                                (`Island::new`, `first_free`): registers the shortcuts\n- `src/window.rs` \
                                (`shortcut_rows`): shows them\n- `src/config.rs` (`save`)\nCheck: the new shortcut \
                                still works after a restart.\nCommand: `make test-preview`\nOpen:\n- What happens when \
                                another app already has the shortcut?";
                    brief.finish(2, Ok(Facts::read(text)));
                }
                self.brief = Some(brief);
            }
            "silence" => self.notice = Some(Notice::text("Je n'ai rien entendu.")),
            "update" | "update-wide" | "update-bar" => update::pretend(update::State::Found),
            "update-menu" => {
                update::pretend(update::State::Found);
                self.settings = Some(Settings::read());
                self.hovered = true;
                self.linger_ticks = u8::MAX;
            }
            "update-loading" | "update-loading-wide" => update::pretend(update::State::Loading(42)),
            "update-ready-wide" => update::pretend(update::State::Ready),
            "update-failed-wide" => update::pretend(update::State::Failed(t!("update.unreachable").into())),
            // To check that a crash leaves its trace in `crash.log`.
            "crash" => panic!("asked for with NOTCHVOX_DEMO=crash"),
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
        self.follow_update(cx);
        // The window was closed while it listened.
        if self.to_window && !self.demo && self.control.as_ref().is_none_or(|(_, control)| control.upgrade().is_none())
        {
            self.cancel_for_window(cx);
        }
        if std::mem::take(&mut self.untranslated) {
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
            let pressed = event.state() == HotKeyState::Pressed;
            if self.escape.is_some_and(|h| h.id() == event.id()) {
                if pressed {
                    self.cancel(cx);
                }
                continue;
            }
            if is(&self.paste_last) {
                if pressed {
                    self.write_last_again(cx);
                }
                continue;
            }
            let press = if is(&self.dictate) {
                Press::Dictate
            } else if is(&self.ask) {
                Press::Ask
            } else if is(&self.prepare) {
                Press::Prepare
            } else if is(&self.order) {
                Press::Order
            } else {
                continue;
            };
            match event.state() {
                HotKeyState::Pressed => self.shortcut_down(press, cx),
                HotKeyState::Released => self.shortcut_up(cx),
            }
        }
        self.hold_escape();
        while let Some(down) = self.mouse.try_recv() {
            if down {
                self.shortcut_down(Press::Dictate, cx);
            } else {
                // After a tap there is nothing to hold, and no key to press again.
                self.shortcut_up(cx);
                if self.phase == Phase::Listening {
                    self.voice.end_on_silence();
                }
            }
        }

        while let Some(event) = self.voice.try_recv() {
            self.on_voice(event, cx);
        }
        self.follow_order(cx);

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
                        if self.phase == Phase::Thinking {
                            self.phase = Phase::Idle;
                            self.complain(Notice::text(t!("speech.nothing")));
                        }
                    } else {
                        self.heard_question(text, cx);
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
        if self.phase == Phase::Listening && !self.pinged && self.meter.live() {
            self.pinged = true;
            if self.voice.config().sounds && !self.demo {
                cue::listening();
            }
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
        if self.settings.is_some() && !self.hovered && !typing_key {
            self.close_settings(cx);
        }

        if self.frame_of_rest.is_multiple_of(15) {
            let front = Hwnd::of_another_app().filter(|front| self.hwnd.is_some_and(|own| own.same_screen(*front)));
            let away = self.edge().is_some() && front.is_some_and(Hwnd::fills_its_screen);
            if away != self.away {
                self.away = away;
                cx.notify();
            }
        }
        // A screen, its scale or the taskbar may change: the island goes back to its edge.
        if let (true, Some(edge), Some(h)) = (self.frame_of_rest.is_multiple_of(90), self.edge(), self.hwnd) {
            std::thread::spawn(move || {
                if !Hwnd::is_dragged() {
                    h.weld(edge, WINDOW_SIZE.0, WINDOW_SIZE.1);
                }
            });
        }
        self.frame_of_rest = self.frame_of_rest.wrapping_add(1);

        let shape = self.window_size();
        // The region is in physical pixels: cut it again when the island is
        // dragged to a monitor with another scale.
        let placed = (shape, self.hwnd.map_or(1.0, |h| h.scale()));
        if Some(placed) != self.placed {
            let initial = self.placed.is_none();
            self.placed = Some(placed);
            let (edge, pill) = (self.edge(), self.is_pill());
            // Win32 calls run on another thread: made from here, inside a GPUI
            // update, the messages they send would arrive re-entrantly.
            if let Some(h) = self.hwnd {
                std::thread::spawn(move || {
                    match edge {
                        Some(edge) if initial => h.weld(edge, WINDOW_SIZE.0, WINDOW_SIZE.1),
                        None if initial && pill => h.place(h.bottom_centre(), WINDOW_SIZE.0, WINDOW_SIZE.1),
                        None if initial => h.place(h.anchor(true), WINDOW_SIZE.0, WINDOW_SIZE.1),
                        _ => {}
                    }
                    h.set_region(shape.0, shape.1, edge);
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

    /// Looks for a newer version, shows it, and gives way to it once it is there.
    fn follow_update(&mut self, cx: &mut Context<Self>) {
        if !self.demo && self.voice.config().updates {
            update::look_sometimes();
        }
        let now = update::state();
        if now == self.update {
            return if now == update::State::Ready && !self.demo && !self.is_busy(cx) { self.restart_updated(cx) };
        }
        if let update::State::Failed(error) = &now
            && !self.demo
        {
            self.notice = Some(Notice::text(t!("update.failed", error = error)));
        }
        self.update = now;
        cx.notify();
    }

    /// Something would be cut short, or lost, if Notchvox stopped now.
    fn is_busy(&self, cx: &App) -> bool {
        let window = self.control.as_ref().and_then(|(_, control)| control.upgrade());
        self.phase != Phase::Idle
            || self.preparing.is_some()
            // A prepared prompt is not kept.
            || self.brief.is_some()
            || history::is_waiting()
            || window.is_some_and(|window| window.read(cx).is_writing(cx))
    }

    fn restart_updated(&mut self, cx: &mut Context<Self>) {
        if update::install() {
            // First: Windows would keep showing the icon of a program that is gone.
            self.tray = None;
            cx.quit();
        }
    }

    /// The blue button: downloads, or starts again without waiting any longer.
    pub fn update_now(&mut self, cx: &mut Context<Self>) {
        match update::state() {
            _ if self.demo => {}
            update::State::Ready => self.restart_updated(cx),
            _ => update::start(),
        }
        cx.notify();
    }

    /// What the blue button says. `None` when there is nothing to install.
    pub fn update_label() -> Option<String> {
        match update::state() {
            update::State::Nothing => None,
            update::State::Found => Some(t!("update.now").into()),
            update::State::Loading(percent) => Some(t!("update.loading", percent = percent)),
            update::State::Ready => Some(t!("update.restart").into()),
            update::State::Failed(_) => Some(t!("update.retry").into()),
        }
    }

    pub fn set_updates(&mut self, on: bool) {
        self.voice.edit(|config| config.updates = on);
        self.remember("updates", on);
        update::forget();
    }

    /// A key was added for the answers: who transcribes stays as it was chosen.
    pub fn read_keys_again(&mut self) {
        let provider = self.voice.config().provider.clone();
        self.voice.choose(&provider);
    }

    /// Hold the shortcut while speaking, or tap it to start and tap it again to
    /// finish. Dictating asks a question too when a conversation is in front.
    fn shortcut_down(&mut self, press: Press, cx: &mut Context<Self>) {
        match self.phase {
            Phase::Listening => self.stop_listening(cx),
            Phase::Thinking => {
                if press == Press::Order && self.driving.as_ref().is_some_and(|driving| driving.asks) {
                    self.agree(cx);
                }
            }
            Phase::Idle => {
                if matches!(press, Press::Dictate | Press::Ask) && self.window_listens(cx) {
                    self.listen_for_window(false, cx);
                    self.pressed = Some(Instant::now());
                    return;
                }
                match press {
                    Press::Dictate => self.start_voice(Mode::Dictation, cx),
                    Press::Ask => self.start_listening(cx),
                    Press::Prepare => self.start_preparing(cx),
                    Press::Order => self.start_order(cx),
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
        } else if self.to_window || self.mode == Some(Mode::Order) {
            self.voice.end_on_silence();
        }
    }

    fn on_voice(&mut self, event: voice::Event, cx: &mut Context<Self>) {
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
                self.heard_question(text, cx);
                return;
            }
            // Its acts may already be done: the bar stays busy until `follow_order` says so,
            // so that Escape stops them.
            voice::Event::Order => {
                self.end_voice();
                self.phase = if self.driving.is_some() { Phase::Thinking } else { Phase::Idle };
                cx.notify();
                return;
            }
            voice::Event::Written { to, sent, shell, text } => {
                self.end_voice();
                // « Envoie » said alone wrote nothing new.
                if !text.is_empty() {
                    self.last_written = Some(text);
                }
                self.written(to, sent, shell);
            }
            voice::Event::Warning(message) => {
                self.notice = Some(Notice::text(message));
                return;
            }
            voice::Event::Nothing => {
                self.driving = None;
                self.end_voice();
                if !dictation && !self.meter.failed() {
                    self.complain(Notice::text(t!("speech.nothing")));
                }
            }
            voice::Event::NoMicrophone => {
                self.driving = None;
                self.end_voice();
                self.complain(no_microphone());
            }
            voice::Event::Error(message) => {
                self.driving = None;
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

    /// The conversation takes it from there. Asked from the bar, it opens for that: on a
    /// new one, or on the one already in sight.
    fn heard_question(&mut self, text: String, cx: &mut Context<Self>) {
        if let Some(preparing) = self.preparing.take() {
            self.heard_task(text, preparing, cx);
            return;
        }
        let asked_there = std::mem::take(&mut self.to_window);
        self.phase = Phase::Idle;
        let cut = self.meter.failed().then(|| t!("microphone.unplugged_midway"));
        self.said = Some(Said::Question(text, history::trace(&std::mem::take(&mut self.spoken)), cut));
        if !asked_there {
            self.open_window(Page::Talk, None, cx);
        }
        cx.notify();
    }

    /// What the bar shows: at rest while it listens for the window.
    fn shown(&self) -> Phase {
        // A question of the order takes the place of the bar.
        let asks = self.driving.as_ref().is_some_and(|driving| driving.asks);
        if self.to_window || asks { Phase::Idle } else { self.phase }
    }

    fn start_order(&mut self, cx: &mut Context<Self>) {
        if !self.voice.ready() {
            self.notice = Some(Notice::text(t!("order.needs_key")));
            cx.notify();
            return;
        }
        // The window the user is in, read while they speak.
        let Some(window) = Hwnd::of_another_app().or(self.behind) else { return };
        self.listen(cx);
        self.mode = Some(Mode::Order);
        let (driving, listener) = order::begin(window, self.voice.config().clone(), self.voice.cloud().cloned());
        self.driving = Some(driving);
        self.voice.start_order(self.meter.record(), listener);
        if let Ok(mut going) = self.going.lock() {
            *going = Some(t!("order.going").into());
        }
    }

    fn follow_order(&mut self, cx: &mut Context<Self>) {
        // The question left, unanswered or put off: that is a no.
        if let Some(driving) = self.driving.as_mut().filter(|driving| driving.asks)
            && self.notice.is_none()
        {
            driving.answer(false);
        }
        while let Some(event) = self.driving.as_mut().and_then(Driving::try_recv) {
            match event {
                order::Event::Doing(what) => self.heard = what,
                order::Event::Confirm(what) => self.notice = Some(self.question_of_order(&what)),
                order::Event::Done(say) | order::Event::Failed(say) => {
                    self.driving = None;
                    self.voice.cancel();
                    self.end_voice();
                    self.notice = (!say.is_empty()).then(|| Notice::text(say));
                }
            }
            cx.notify();
        }
    }

    fn question_of_order(&self, what: &str) -> Notice {
        let keys = self.order.map_or(String::new(), |(_, keys)| {
            keys.iter().map(|key| i18n::key(key)).collect::<Vec<_>>().join(" + ")
        });
        let text = t!("order.confirm", what = what, keys = keys);
        Notice { since: Instant::now(), text, action: Some(NoticeAction::Agree) }
    }

    /// The user's yes, by the shortcut or by the button.
    fn agree(&mut self, cx: &mut Context<Self>) {
        self.notice = None;
        if let Some(driving) = &mut self.driving {
            driving.answer(true);
        }
        cx.notify();
    }

    /// The window is in front, on a conversation: what is said there belongs to it.
    fn window_listens(&self, cx: &App) -> bool {
        self.control.as_ref().and_then(|(_, control)| control.upgrade()).is_some_and(|c| c.read(cx).listens())
    }

    /// Records a question for the window. With `hands_free`, silence ends it.
    pub fn listen_for_window(&mut self, hands_free: bool, cx: &mut Context<Self>) {
        if self.phase != Phase::Idle {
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

    /// Records a task, and finds meanwhile where the agent it is for works.
    fn start_preparing(&mut self, cx: &mut Context<Self>) {
        self.start_listening(cx);
        if self.phase != Phase::Listening {
            return;
        }
        let to = Recipient { agent: self.target.clone(), app: self.writes_in.clone() };
        let (agent, app) = (to.agent.clone(), to.app.as_ref().map(|(app, _)| *app));
        let going = self.going.clone();
        if let Ok(mut going) = going.lock() {
            *going = Some(t!("brief.going").into());
        }
        let folders = std::thread::spawn(move || {
            let folders = place::folders(app, agent.as_ref());
            if let (Some(folder), Ok(mut going)) = (&folders.sure, going.lock()) {
                *going = Some(t!("brief.going_for", project = brief::project(folder)));
            }
            folders
        });
        self.preparing = Some(Preparing { to, folders });
    }

    /// The window shows it from there on.
    fn heard_task(&mut self, text: String, preparing: Preparing, cx: &mut Context<Self>) {
        self.phase = Phase::Idle;
        self.briefs += 1;
        let number = self.briefs;
        let reader = brief_for::reader(&self.voice.config().brief_for, None);
        self.brief = Some(Brief::new(text, preparing.to, reader, number));
        if self.meter.failed() {
            self.notice = Some(Notice::text(t!("microphone.unplugged_midway")));
        }
        self.open_window(Page::Brief, None, cx);
        let finding = cx.background_spawn(async move { preparing.folders.join().unwrap_or_default() });
        cx.spawn(async move |this, cx| {
            let folders = finding.await;
            let _ = this.update(cx, |island, cx| {
                // Another task, or another folder, came first.
                let Some(brief) = island.brief.as_mut().filter(|brief| brief.number == number) else { return };
                brief.reader = brief_for::reader(&island.voice.config().brief_for, folders.agent.as_deref());
                if let Some(folder) = brief.found(folders) {
                    island.look_in(folder, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn brief(&self) -> Option<&Brief> {
        self.brief.as_ref()
    }

    /// Has Claude Code look through that folder for the task.
    pub fn look_in(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        let Some(brief) = &mut self.brief else { return };
        self.briefs += 1;
        let number = self.briefs;
        let stop = brief.search(folder.clone(), number);
        let (task, config) = (brief.task.clone(), self.voice.config().clone());
        let search = cx.background_spawn(async move { brief::write(&task, &folder, &config, &stop) });
        cx.spawn(async move |this, cx| {
            let result = search.await;
            let _ = this.update(cx, |island, cx| {
                let done = island.brief.as_mut().is_some_and(|brief| brief.finish(number, result));
                let closed = island.control.as_ref().is_none_or(|(_, control)| control.upgrade().is_none());
                if done && closed {
                    island.open_window(Page::Brief, None, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub fn stop_brief(&mut self, cx: &mut Context<Self>) {
        if let Some(brief) = &mut self.brief {
            brief.stop();
        }
        cx.notify();
    }

    /// The user changed it.
    pub fn correct_brief(&mut self, text: String) {
        if let Some(brief) = &mut self.brief {
            brief.text = text;
        }
    }

    /// Writes it for the agent the user was with when saying the task. Nothing is sent.
    pub fn hand_over_brief(&mut self, text: String, cx: &mut Context<Self>) {
        let Some(to) = self.brief.as_ref().map(|brief| brief.to.clone()) else { return };
        self.write_for(text, to.agent, to.app.map(|(app, _)| app), cx);
    }

    /// Writes an answer where the user works. Nothing is sent.
    pub fn hand_over(&mut self, text: String, cx: &mut Context<Self>) {
        self.write_for(text, self.target.clone(), self.writes_in.as_ref().map(|(app, _)| *app), cx);
    }

    fn write_for(&mut self, text: String, to: Option<Agent>, app: Option<Hwnd>, cx: &mut Context<Self>) {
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
        self.phase = Phase::Idle;
    }

    /// Expands the idle capsule while the mouse is over it and folds it back
    /// shortly after the mouse leaves. Polled: once the window's clickable
    /// region is cut to the island, Windows no longer tells GPUI that the
    /// mouse left.
    fn track_hover(&mut self, cx: &mut Context<Self>) {
        let Some(h) = self.hwnd else { return };
        if self.shown() != Phase::Idle {
            self.leave_ticks = 0;
            return;
        }
        let (w, height) = self.window_size();
        let over = h.cursor_over(w, height, self.edge());
        let waits = over && !self.hovered && self.edge().is_some() && self.dwell_ticks < DWELL_TICKS;
        self.dwell_ticks = if waits { self.dwell_ticks + 1 } else { 0 };
        if waits {
            return;
        }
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
                if island.phase == Phase::Idle {
                    island.notice = None;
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
            Action::BriefFor(reader) => {
                if let Some(brief) = &mut self.brief {
                    brief.write_for(reader);
                }
                let chosen = brief_for::remember(&self.voice.config().brief_for, reader);
                self.voice.edit(|config| config.brief_for = chosen.clone());
                self.remember("brief_for", chosen);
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
            Action::Bar(id) => {
                self.voice.edit(|config| config.bar = id.into());
                self.remember("bar", id);
                // Placed again at the next tick, at its new place.
                (self.placed, self.motion, self.hovered) = (None, None, false);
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
    pub fn shortcuts(&self) -> [(&'static str, Option<&'static [&'static str]>); 4] {
        [
            (t!("bar.dictate"), self.dictate.map(|(_, keys)| keys)),
            (t!("bar.ask"), self.ask.map(|(_, keys)| keys)),
            (t!("brief.shortcut"), self.prepare.map(|(_, keys)| keys)),
            (t!("bar.paste_last"), self.paste_last.map(|(_, keys)| keys)),
        ]
    }

    /// The same for orders, once they are on.
    pub fn order_shortcut(&self) -> Option<(&'static str, Option<&'static [&'static str]>)> {
        let on = self.voice.config().takes_orders();
        on.then(|| (t!("order.shortcut"), self.order.map(|(_, keys)| keys)))
    }

    /// May the model that understands orders also get what the window shows?
    pub fn set_sees(&mut self, on: bool) {
        self.voice.edit(|config| config.control_sees = on);
        self.remember("control_sees", on);
    }

    /// Works at once: the shortcut is taken, or given back to the other apps.
    pub fn set_orders(&mut self, on: bool, cx: &mut Context<Self>) {
        let control = if on { "model" } else { "off" };
        self.voice.edit(|config| config.control = control.into());
        self.remember("control", control);
        if on {
            if self.order.is_none() {
                self.order = self.hotkeys.as_ref().and_then(|manager| first_free(manager, &order_keys()));
            }
            std::thread::spawn(hands::find_apps);
            return;
        }
        if self.driving.is_some() {
            self.cancel(cx);
        }
        if let (Some((hotkey, _)), Some(manager)) = (self.order.take(), &self.hotkeys) {
            let _ = manager.unregister(hotkey);
        }
    }

    pub fn set_sounds(&mut self, on: bool) {
        self.voice.edit(|config| config.sounds = on);
        self.remember("sounds", on);
    }

    /// Finds where the dictation will land, for the bar to say it while the user speaks.
    fn tell_where(&self, to: Option<&Agent>) {
        let going = self.going.clone();
        if let Some(agent) = to {
            if let Ok(mut going) = going.lock() {
                *going = Some(agent.label());
            }
            return;
        }
        let app = self.demo.then(|| "Slack".to_string()).or_else(|| self.writes_in.as_ref().map(|(_, name)| name.clone()));
        std::thread::spawn(move || {
            let (place, agent) = place::destination(false);
            let said = destination(place, agent, app);
            if let Ok(mut going) = going.lock() {
                *going = said;
            }
        });
    }

    fn going(&self) -> Option<String> {
        self.going.lock().ok().and_then(|going| going.clone())
    }

    /// Escape is taken from the other apps only while a recording can be cancelled.
    /// The window has its own, for what it records.
    fn hold_escape(&mut self) {
        let Some(manager) = &self.hotkeys else { return };
        let wanted = self.phase != Phase::Idle && !self.to_window;
        match (wanted, self.escape) {
            (true, None) => {
                let key = HotKey::new(None, Code::Escape);
                self.escape = manager.register(key).is_ok().then_some(key);
            }
            (false, Some(key)) => {
                let _ = manager.unregister(key);
                self.escape = None;
            }
            _ => {}
        }
    }

    /// The last dictation, written again where the user is now: it went to the wrong
    /// place, or the app lost it.
    fn write_last_again(&mut self, cx: &mut Context<Self>) {
        if self.phase != Phase::Idle {
            return;
        }
        let Some(text) = self.last_written.clone() else {
            self.notice = Some(Notice::text(t!("last.none")));
            cx.notify();
            return;
        };
        let config = self.voice.config().clone();
        std::thread::spawn(move || {
            if let Err(err) = voice::type_in(&text, &config) {
                journal::note(t!("last.failed", error = format_args!("{err:#}")));
            }
        });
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

    /// The edge it is welded to. `None` when it floats.
    fn edge(&self) -> Option<Edge> {
        match self.voice.config().bar.as_str() {
            "floating" | "pill" => None,
            "bottom" => Some(Edge::Bottom),
            _ => Some(Edge::Top),
        }
    }

    /// A small dark pill in the middle, just above the taskbar, that never moves: the
    /// way most dictation apps show themselves.
    fn is_pill(&self) -> bool {
        self.voice.config().bar == "pill"
    }

    /// Nothing to show until it is used.
    fn is_gone(&self) -> bool {
        let used = self.settings.is_some() || self.notice.is_some() || self.hovered;
        let at_rest = self.shown() == Phase::Idle && !used && self.motion.is_none();
        at_rest && (self.away || self.voice.config().bar == "hidden")
    }

    /// Logical size of the visible (and clickable) shape, centred in the window, at
    /// its bottom or at the top when it is welded there.
    fn window_size(&self) -> (f32, f32) {
        if self.is_gone() {
            return (0.0, 0.0);
        }
        if self.edge().is_some() {
            // With its flares, and nothing between it and the edge.
            let wide = PILL_W + 2.0 * FLARE;
            return match self.shown() {
                Phase::Idle if self.settings.is_some() || self.notice.is_some() => {
                    (wide, self.menu_height() + self.notice_height() + PILL_H + 8.0)
                }
                // The spring goes a little too far before it settles.
                Phase::Idle if self.hovered || self.motion.is_some() => (wide + 8.0, PILL_H + 6.0),
                Phase::Idle => (TAB_W + 2.0 * FLARE, TAB_H + 2.0),
                Phase::Listening | Phase::Thinking => (wide, PILL_H + 2.0),
            };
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
        }
    }

    fn start_listening(&mut self, cx: &mut Context<Self>) {
        if self.phase == Phase::Listening || self.phase == Phase::Thinking {
            return;
        }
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
        if mode == Mode::Dictation {
            self.tell_where(to.as_ref());
        }
        self.voice.start(mode, self.meter.record(), to);
    }

    fn listen(&mut self, cx: &mut Context<Self>) {
        self.phase = Phase::Listening;
        self.pinged = false;
        if let Ok(mut going) = self.going.lock() {
            *going = None;
        }
        self.settings = None;
        self.over = None;
        self.mode = None;
        self.pressed = None;
        self.notice = None;
        self.to_window = false;
        self.preparing = None;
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

    /// Nothing will be written nor asked. A question leaves the bar open, for long enough
    /// to pick something else.
    fn cancel(&mut self, cx: &mut Context<Self>) {
        if self.phase == Phase::Idle {
            return;
        }
        let question = !matches!(self.mode, Some(Mode::Dictation | Mode::Order)) && self.driving.is_none();
        let acting = self.phase == Phase::Thinking;
        if self.mode.is_none() {
            self.speech.send(speech::Command::Stop);
        }
        self.voice.cancel();
        self.end_voice();
        self.preparing = None;
        if self.driving.take().is_some() && acting {
            self.notice = Some(Notice::text(t!("order.stopped")));
        }
        if question {
            self.hovered = true;
            self.linger_ticks = LINGER_TICKS;
            (self.leave_ticks, self.motion) = (0, None);
        }
        cx.notify();
    }

    // ---------------------------------------------------------------- render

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
        // The pill stays where it is.
        let (hwnd, edge) = (self.hwnd.filter(|_| !self.is_pill()), self.edge());
        move |_, _, _| {
            if let Some(h) = hwnd {
                h.start_drag(edge);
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

    /// What the bar is made of. Floating, smoked glass with a bright hairline. Welded, a
    /// black that goes on from the edge of the screen, flares included. What is added to
    /// it later comes on top.
    fn skin(&self, body: Div, radius: f32, fill: Background) -> Div {
        let body = body.relative().border_1();
        if self.is_pill() {
            // Solid, not glass: it must read the same over any window.
            let glass = self.glass.clone();
            let no_glass = canvas(
                move |_, _, _| {
                    if let Some(glass) = &glass {
                        glass.set_shape(0., 0., 0., 0., 0.);
                    }
                },
                |_, _, _, _| {},
            );
            return body.rounded(px(radius)).bg(rgba(color::PILL_SOLID)).border_color(rgba(color::RIM)).child(no_glass);
        }
        let Some(edge) = self.edge() else {
            return body.rounded(px(radius)).bg(fill).border_color(rgba(color::EDGE)).child(self.glass(radius));
        };
        let glass = self.glass.clone();
        let shape = canvas(
            move |_, _, _| {
                if let Some(glass) = &glass {
                    glass.set_shape(0., 0., 0., 0., 0.);
                }
            },
            move |bounds, _, window, _| {
                let (fill, rim) = welded_outline(bounds, radius, edge);
                if let Some(path) = fill {
                    window.paint_path(path, gpui_kit::black());
                }
                if let Some(path) = rim {
                    window.paint_path(path, rgba(color::RIM));
                }
            },
        );
        // Its own border takes the same room as the other one's.
        body.border_color(rgba(0)).child(shape.absolute().top(px(-1.)).bottom(px(-1.)).left(px(-1.)).right(px(-1.)))
    }

    /// A surface tint: see-through over glass, solid when there is none.
    fn tint(&self, over_glass: u32) -> Rgba {
        rgba(if self.glass.is_some() { over_glass } else { color::PANEL_SOLID })
    }

    /// Shared shell for every pill state.
    fn pill(&self, width: f32) -> Div {
        let body = div()
            .w(px(width))
            .h(px(44.))
            .px(px(5.))
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(px(13.))
            .text_color(rgb(color::FOREGROUND))
            .on_mouse_down(MouseButton::Left, self.drag());
        self.skin(body, PILL_H / 2., self.tint(color::PILL).into())
    }

    /// Shown above the bar, or above the composer during a conversation.
    fn render_notice(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.notice.clone().map(|notice| {
            // « C'est écrit » comes back after every dictation: one line, one button.
            let sends = matches!(notice.action, Some(NoticeAction::Send(_)));
            let later = match notice.action {
                Some(NoticeAction::Agree) => t!("order.no"),
                _ => t!("bar.later"),
            };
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
                        NoticeAction::Agree => t!("order.go"),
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
                                    NoticeAction::Agree => this.agree(cx),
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
                                .child(later)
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
        if self.is_gone() {
            return div().into_any_element();
        }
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
            .gap(px(6.))
            // The message is on the side of the screen's middle.
            .map(|s| match self.edge() {
                Some(Edge::Top) => s.justify_start().child(bar).children(notice),
                _ => s.justify_end().children(notice).child(bar),
            })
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
        let line = div().mx(px(14.)).h(px(1.)).bg(rgba(color::BORDER));
        let bar = div()
            // The hairline and the border above take the place of the pill's own.
            .h(px(PILL_H - 2.))
            .px(px(5.))
            .flex()
            .items_center()
            .gap(px(4.))
            .cursor_move()
            .on_mouse_down(MouseButton::Left, self.drag())
            .children(self.bar_parts(1.0, cx));
        let fill = linear_gradient(
            180.,
            linear_color_stop(self.tint(color::PANEL_TOP), 0.),
            linear_color_stop(self.tint(color::PANEL), 1.),
        );
        let body = div().w(px(PILL_W)).flex().flex_col().text_color(rgb(color::FOREGROUND));
        self.skin(body, PILL_H / 2., fill)
            // The bar stays on its edge, the menu grows away from it.
            .map(|s| match self.edge() {
                Some(Edge::Top) => s.child(bar).child(line).child(menu),
                _ => s.child(menu).child(line).child(bar),
            })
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
            aside: to.as_ref().map_or(Aside::Nothing, |agent| Aside::Project(agent.place())),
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
            let details = agent.details();
            let says = match self.voice.config().send.as_str() {
                "direct" => t!("send.agent_direct", details = details),
                "voice" => t!("send.agent_voice", details = details),
                _ => t!("send.agent_click", details = details),
            };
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
            Menu::Home => {
                let more = u8::from(orca::installed()) + u8::from(self.update != update::State::Nothing);
                2.0 * MENU_PAD + (5.0 + f32::from(more)) * MENU_ROW_H + 9.0
            }
            _ => {
                let choices = self.menu_choices(settings).len();
                let group = if settings.menu == Menu::Target && choices > 1 { MENU_GROUP_H } else { 0.0 };
                MENU_PAD + MENU_ROW_H + choices as f32 * MENU_ROW_H + group + MENU_SAYS_H
            }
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
                .children(self.menu_update(cx))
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
        let mut rows: Vec<_> =
            choices.into_iter().enumerate().map(|(at, choice)| self.menu_choice(at, choice, cx)).collect();
        // The app in front is one thing; the agents below may be out of sight.
        if settings.menu == Menu::Target && rows.len() > 1 {
            let group = div()
                .flex_none()
                .h(px(MENU_GROUP_H))
                .pl(px(25.))
                .pb(px(3.))
                .flex()
                .items_end()
                .text_size(px(12.))
                .text_color(rgb(color::MUTED_FG))
                .child(t!("send.in_orca"));
            rows.insert(1, group.into_any_element());
        }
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

    /// The newer version, first and in blue.
    fn menu_update(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if self.update == update::State::Nothing {
            return None;
        }
        let label = Self::update_label()?;
        let row = Self::menu_row("update")
            .text_color(rgb(color::UPDATE_DOT))
            .font_weight(FontWeight::MEDIUM)
            .child(svg().path(ICON_UPDATE).flex_none().size(px(15.)).text_color(rgb(color::UPDATE_DOT)))
            .child(div().flex_1().child(label))
            .child(div().text_color(rgb(color::MUTED_FG)).child(update::version()));
        Some(row.on_click(cx.listener(|this, _, _, cx| this.update_now(cx))))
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
                    .max_w(px(150.))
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
        let welded = self.edge().is_some();
        let (rest_w, rest_h) = if welded { (TAB_W, TAB_H) } else { (REST_W, REST_H) };
        let height = lerp(rest_h, PILL_H, p);
        let body = div()
            .w(px(lerp(rest_w, PILL_W, p)))
            .h(px(height))
            // Expanded and resting share a vertical centre: no jump. Welded, they share the edge.
            .when(!welded, |s| s.mb(px(lerp((PILL_H - REST_H) / 2., 0., p))))
            .cursor_move()
            .on_mouse_down(MouseButton::Left, self.drag());
        let mut shell =
            self.skin(body, if welded { lerp(7., 20., p) } else { height / 2. }, self.tint(color::PILL).into());
        if mark > 0.0 {
            // In colour while the microphone is open, even when nobody speaks.
            let fill = if self.meter.is_open() { color::ACCENT } else { color::MUTED_FG };
            let tall = if welded { 0.5 } else { 1.0 };
            shell = shell.child(
                div().absolute().inset_0().flex().items_center().justify_center().gap(px(3.)).opacity(mark).children(
                    [4.0, 8.0, 12.0, 8.0, 4.0]
                        .map(move |height| div().w(px(2.)).h(px(height * tall)).rounded_full().bg(rgb(fill))),
                ),
            );
        }
        if mark > 0.0 && self.update != update::State::Nothing {
            let dot = div().absolute().inset_0().pr(px(10.)).flex().items_center().justify_end().opacity(mark);
            shell = shell.child(dot.child(Self::update_dot()));
        }
        // What does not fit yet is cut here: the flares are outside.
        let parts = div()
            .size_full()
            .px(px(lerp(2., 4., p)))
            .flex()
            .items_center()
            .gap(px(lerp(0., 4., p)))
            .overflow_hidden()
            .children(self.bar_parts(p, cx));
        shell.child(parts).into_any_element()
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
                .relative()
                .size(px(size))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .opacity(sides)
                .children(
                    (part == Part::Settings && self.update != update::State::Nothing)
                        .then(|| Self::update_dot().absolute().top(px(7.)).right(px(7.))),
                )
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
            .on_click(cx.listener(|this, _, _, cx| this.open_window(Page::Talk, None, cx)));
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

    fn update_dot() -> Div {
        div().flex_none().size(px(5.)).rounded_full().bg(rgb(color::UPDATE_DOT))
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
        let order = self.mode == Some(Mode::Order);
        let going = self.going().filter(|_| dictation || order || self.preparing.is_some());
        // The latest words matter most: with the place beside them, fewer of the first.
        let room = if going.is_some() { 26 } else { 38 };
        let middle = div().flex_1().min_w_0().flex().items_center().justify_center().gap(px(10.));
        let middle = if !self.meter.live() && !self.demo {
            // No bars before the sound: moving bars would say "speak now".
            middle.text_color(rgb(color::MUTED_FG)).child(t!("bar.starting"))
        } else if self.heard.is_empty() {
            // White in the pill; blue elsewhere for a dictation.
            middle.child(self.bars(if dictation && !self.is_pill() { color::ACCENT } else { color::FOREGROUND }))
        } else {
            middle
                .child(self.live_mark())
                .child(div().min_w_0().overflow_hidden().whitespace_nowrap().child(tail(&self.heard, room)))
        };
        let going = going.map(|going| {
            div()
                .flex_none()
                .max_w(px(150.))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(12.))
                .text_color(rgb(color::MUTED_FG))
                .child(format!("→ {going}"))
        });
        self.pill(PILL_W)
            .child(Self::icon_button_sized("cancel", ICON_X, false, 34., cx.listener(|this, _, _, cx| this.cancel(cx))))
            .child(middle.min_w_0().overflow_hidden())
            .children(going)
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
}

impl Render for Island {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Animate at the display's frame rate while the capsule moves.
        if self.motion.is_some_and(|m| !m.done()) {
            window.request_animation_frame();
        }
        let content: AnyElement = match self.shown() {
            Phase::Idle => self.render_idle(cx),
            Phase::Listening => self.render_listening(cx).into_any_element(),
            Phase::Thinking => self.render_thinking(cx).into_any_element(),
        };
        div()
            .track_focus(&self.focus)
            .font_family(UI_FONT)
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .map(|s| if self.edge() == Some(Edge::Top) { s.justify_start() } else { s.justify_end() })
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    // One step back at a time.
                    if !this.leave_settings(window, cx) {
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
    use super::{Duration, Instant, Notice, Place, destination, no_microphone, short_name, tail};

    #[test]
    fn the_bar_says_where_the_words_go() {
        assert_eq!(destination(Place::Agent, Some("claude"), None).as_deref(), Some("Claude Code"));
        assert_eq!(destination(Place::Agent, None, None).as_deref(), Some("un agent"));
        assert_eq!(destination(Place::Shell, None, Some("Windows Terminal".into())).as_deref(), Some("terminal, sans Entrée"));
        assert_eq!(destination(Place::App, None, Some("Slack".into())).as_deref(), Some("Slack"));
        assert_eq!(destination(Place::App, None, None), None);
    }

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
        assert_eq!(short_name("Casque (AirPods Pro de Camille - Find My)"), "AirPods Pro de Camille");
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
