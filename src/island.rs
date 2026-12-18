//! The floating island: a small pill at the bottom of the screen that grows
//! into a voice bar while listening and into a card when the agent answers.

use std::cell::Cell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::{Duration, Instant};

use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::*;

use crate::agent::{Conversation, MODEL_LABEL, Reply, SignInRequired};
use crate::audio::{self, Kind, Meter, Microphone};
use crate::glass::Glass;
use crate::config::{self, Config};
use crate::speech::{self, Speech};
use crate::voice::{self, Mode, Voice};
use crate::win::Hwnd;

/// Smoked glass: dark, slightly blue tints over the blurred desktop, light
/// veils for what is raised on it, and a single accent.
mod color {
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
const CODE_FONT: &str = "Cascadia Mono";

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
const PILL_W: f32 = 476.0;
/// One line of the microphone list.
const ROW_H: f32 = 44.0;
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
const ICON_KEYBOARD: &str = "icons/keyboard.svg";
const ICON_DEVICES: &str = "icons/settings-2.svg";
const ICON_CHECK: &str = "icons/check.svg";
const ICON_X: &str = "icons/x.svg";
const ICON_STOP: &str = "icons/square.svg";
const ICON_GLOBE: &str = "icons/globe.svg";
const ICON_SEND: &str = "icons/arrow-up.svg";
const ICON_ALERT: &str = "icons/circle-alert.svg";

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Idle,
    Listening,
    Thinking,
    Typing,
}

/// A short message above the idle capsule, with an optional button. It leaves
/// on its own once there was time to read it.
#[derive(Clone)]
struct Notice {
    since: Instant,
    text: String,
    action: Option<(&'static str, &'static str)>,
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

fn no_microphone() -> Notice {
    Notice {
        since: Instant::now(),
        text: "Windows ne voit aucun micro. Reconnecte ton casque ou branche un micro, puis réessaie.".into(),
        action: Some(("Ouvrir les réglages du son", "ms-settings:sound")),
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

/// Why a question got no answer, as shown to the user.
struct Failure {
    title: &'static str,
    text: String,
    /// A command that fixes it, to copy into a terminal.
    command: Option<&'static str>,
}

impl From<anyhow::Error> for Failure {
    fn from(err: anyhow::Error) -> Self {
        match err.downcast_ref::<SignInRequired>() {
            Some(e) => Self { title: "Connexion à Claude requise", text: e.help.into(), command: Some(e.command) },
            None => Self { title: "La réponse n'est pas arrivée", text: format!("{err:#}"), command: None },
        }
    }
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
    /// The microphone list, while it is open.
    devices: Option<Vec<Microphone>>,
    levels: VecDeque<f32>,
    conversation: Conversation,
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
    hands_free: bool,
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
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Pose une question…"));
        cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { .. } => this.submit(window, cx),
            // The round button turns from "speak" into "send".
            InputEvent::Change => cx.notify(),
            _ => {}
        })
        .detach();

        // The first free shortcut wins: another program may already own one.
        let dictate: [Shortcut; 3] = [
            (Modifiers::CONTROL | Modifiers::SHIFT, Code::Space, &["Ctrl", "Maj", "Espace"]),
            (Modifiers::CONTROL | Modifiers::ALT, Code::Space, &["Ctrl", "Alt", "Espace"]),
            (Modifiers::CONTROL | Modifiers::SHIFT, Code::F9, &["Ctrl", "Maj", "F9"]),
        ];
        let ask: [Shortcut; 2] = [
            (Modifiers::CONTROL | Modifiers::ALT, Code::KeyM, &["Ctrl", "Alt", "M"]),
            (Modifiers::CONTROL | Modifiers::SHIFT, Code::F10, &["Ctrl", "Maj", "F10"]),
        ];
        let hotkeys = GlobalHotKeyManager::new().map_err(|err| eprintln!("murmure: raccourcis: {err}")).ok();
        let first_free = |candidates: &[Shortcut]| {
            let manager = hotkeys.as_ref()?;
            candidates.iter().find_map(|(mods, code, label)| {
                let hotkey = HotKey::new(Some(*mods), *code);
                manager.register(hotkey).is_ok().then_some((hotkey, *label))
            })
        };
        let (dictate, ask) = (first_free(&dictate), first_free(&ask));
        if dictate.is_none() {
            eprintln!("murmure: aucun raccourci libre pour dicter");
        }

        let hwnd = Hwnd::from_window(window);
        if let Some(h) = hwnd {
            h.make_tool_window();
        }
        let glass = hwnd.and_then(|h| {
            Glass::new(h.hwnd()).map_err(|err| eprintln!("murmure: effet verre indisponible: {err}")).ok().map(Rc::new)
        });

        // ~30 fps pump: hotkey, speech events, mic level, window size.
        cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(33)).await;
            if this.update_in(cx, |island, window, cx| island.tick(window, cx)).is_err() {
                break;
            }
        })
        .detach();

        let (config, problem) = Config::load();
        let language = std::env::var("MURMURE_LANG").unwrap_or_else(|_| "fr-FR".into());
        let mut island = Self {
            phase: Phase::Idle,
            hovered: false,
            heard: String::new(),
            pending: None,
            turns: Vec::new(),
            notice: problem.map(Notice::text),
            devices: None,
            levels: VecDeque::from(vec![0.0; BAR_COUNT]),
            conversation: Conversation::default(),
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
            hands_free: false,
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
        island
    }

    /// `MURMURE_DEMO=hover|listening|transcribing|thinking|silence|panel` opens the island in that
    /// state with sample content, to check the design without speaking.
    fn apply_demo(&mut self) {
        let Ok(demo) = std::env::var("MURMURE_DEMO") else { return };
        match demo.as_str() {
            "hover" => self.hovered = true,
            "notice" => {
                self.notice = Some(Notice {
                    since: Instant::now(),
                    text: "Windows bloque la dictée tant que « Reconnaissance vocale en ligne » est désactivée. \
                           Active-la, puis réessaie. En attendant, tu peux taper ta question."
                        .into(),
                    action: Some(("Ouvrir les paramètres", "ms-settings:privacy-speech")),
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
            "devices" => {
                let microphone = |name: &str, kind, default| Microphone { name: name.into(), kind, default };
                self.devices = Some(vec![
                    microphone("Casque (AirPods Pro de kevin)", Kind::Wireless, true),
                    microphone("Microphone (Elgato Wave Go)", Kind::Usb, false),
                ]);
                // No mouse to keep it open.
                self.hovered = true;
                self.linger_ticks = u8::MAX;
            }
            "silence" => self.notice = Some(Notice::text("Je n'ai rien entendu.")),
            "thinking" => {
                self.phase = Phase::Thinking;
                self.pending = Some("Quel temps fera-t-il demain à Lyon ?".into());
            }
            "error" => self.turns.push(Turn {
                question: "hello".into(),
                reply: Err(anyhow::Error::new(SignInRequired {
                    help: "Claude Code n'est pas connecté sur ce PC. Lance cette commande dans un terminal, \
                           connecte-toi dans le navigateur, puis réessaie.",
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

    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
                            self.notice = Some(Notice::text("Je n'ai rien entendu."));
                        }
                    } else {
                        self.ask(text, window, cx);
                    }
                }
                speech::Event::Error(message) => {
                    self.meter.stop();
                    if self.phase == Phase::Listening {
                        self.phase = Phase::Idle;
                    }
                    self.notice = Some(Notice::text(message));
                }
                speech::Event::PrivacyRequired => {
                    self.meter.stop();
                    if self.phase == Phase::Listening {
                        self.phase = Phase::Idle;
                    }
                    self.notice = Some(Notice {
                        since: Instant::now(),
                        text: "Windows bloque la dictée tant que « Reconnaissance vocale en ligne » est désactivée. \
                               Active-la, puis réessaie. En attendant, tu peux taper ta question."
                            .into(),
                        action: Some(("Ouvrir les paramètres", "ms-settings:privacy-speech")),
                    });
                }
            }
            cx.notify();
        }

        // Windows' recognizer waits in silence for a microphone that is not there.
        if self.phase == Phase::Listening && self.mode.is_none() && self.meter.failed() {
            self.speech.send(speech::Command::Stop);
            self.end_voice();
            self.notice = Some(no_microphone());
            cx.notify();
        }
        if self.phase == Phase::Listening {
            self.levels.pop_front();
            self.levels.push_back(self.meter.level());
            self.frame = self.frame.wrapping_add(1);
            cx.notify();
        }
        if self.phase == Phase::Thinking {
            self.frame = self.frame.wrapping_add(1);
            cx.notify();
        }

        self.track_hover(cx);
        self.expire_notice(cx);
        if self.devices.is_some() && !self.hovered {
            self.close_devices(cx);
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
                let to_agent = (self.phase == Phase::Typing || self.panel_open())
                    && self.hwnd.is_some_and(Hwnd::in_front);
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
        if pressed.elapsed() < TAP {
            self.hands_free = true;
            cx.notify();
        } else {
            self.stop_listening(cx);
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
            voice::Event::Question(text) => {
                self.end_voice();
                self.ask(text, window, cx);
                return;
            }
            voice::Event::Pasted => self.end_voice(),
            voice::Event::Nothing => {
                self.end_voice();
                if !dictation && !self.meter.failed() {
                    self.notice = Some(Notice::text("Je n'ai rien entendu."));
                }
            }
            voice::Event::NoMicrophone => {
                self.end_voice();
                self.notice = Some(no_microphone());
            }
            voice::Event::Error(message) => {
                self.end_voice();
                self.notice = Some(Notice::text(message));
            }
        }
        // What was said before is kept; the user must know the rest is not.
        if self.notice.is_none() && self.meter.failed() {
            self.notice = Some(Notice::text(
                "Le micro a décroché pendant que tu parlais : la fin de ta phrase manque sans doute. \
                 Vérifie que tes écouteurs sont toujours connectés à ce PC, puis réessaie.",
            ));
        }
        cx.notify();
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
        if self.phase != Phase::Idle || self.panel_open() {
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

    fn open_devices(&mut self, cx: &mut Context<Self>) {
        if self.devices.is_some() {
            self.close_devices(cx);
            return;
        }
        let list = cx.background_spawn(async { audio::microphones() });
        cx.spawn(async move |this, cx| {
            let list = list.await;
            let _ = this.update(cx, |island, cx| {
                if island.phase == Phase::Idle && !island.panel_open() {
                    island.notice = None;
                    island.devices = Some(list);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn close_devices(&mut self, cx: &mut Context<Self>) {
        if !self.hovered {
            // Read the open position before it goes, so the capsule folds back.
            self.start_motion(0.0);
        }
        self.devices = None;
        cx.notify();
    }

    /// An empty name lets Murmure choose.
    fn pick_device(&mut self, name: &str, cx: &mut Context<Self>) {
        self.meter.set_wanted(name);
        self.close_devices(cx);
        if let Err(err) = config::save_microphone(name) {
            self.notice = Some(Notice::text(format!("Ce choix ne sera pas retenu au prochain lancement : {err}")));
        }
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
        if self.notice.is_some() || self.devices.is_some() {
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
        match self.phase {
            Phase::Idle if self.devices.is_some() => {
                let rows = self.devices.as_ref().map_or(0, Vec::len) + 1;
                (PILL_W + 20.0, rows as f32 * ROW_H + 84.0)
            }
            Phase::Idle if self.notice.is_some() => (PILL_W + 20.0, 150.0),
            // Wide while open or still folding, so the fold is not clipped.
            Phase::Idle if self.hovered || self.motion.is_some() => (PILL_W + 20.0, 56.0),
            // Resting: just the capsule plus a few pixels to grab it by.
            Phase::Idle => (84.0, 36.0),
            Phase::Listening => (490.0, 60.0),
            Phase::Thinking => (420.0, 60.0),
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
        self.voice.start(mode, self.meter.record());
    }

    fn listen(&mut self, cx: &mut Context<Self>) {
        self.phase = Phase::Listening;
        self.devices = None;
        self.mode = None;
        self.pressed = None;
        self.hands_free = false;
        self.notice = None;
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
        cx.notify();
    }

    fn start_typing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.phase = Phase::Typing;
        self.notice = None;
        self.devices = None;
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
        let task = cx.background_spawn(async move {
            let reply = conversation.ask(&question).map_err(Failure::from);
            (conversation, question, reply)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (conversation, question, reply) = task.await;
            let _ = this.update_in(cx, |island, window, cx| {
                if island.generation != generation {
                    return;
                }
                if reply.is_ok() {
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

    fn shortcut(name: &'static str, keys: &'static [&'static str]) -> Vec<AnyElement> {
        let name = div().pr(px(3.)).child(name).into_any_element();
        std::iter::once(name).chain(keys.iter().map(|key| Self::kbd(key).into_any_element())).collect()
    }

    fn kbd(label: &'static str) -> impl IntoElement {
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
            .child(label)
    }

    /// Live waveform. While the room is quiet the bars breathe gently
    /// instead of collapsing into a dotted line.
    fn bars(&self) -> impl IntoElement {
        let t = self.frame as f32 * 0.18;
        div().flex().items_center().gap(px(2.)).h(px(22.)).children(self.levels.iter().enumerate().map(|(i, level)| {
            let idle = 0.10 + 0.07 * (t + i as f32 * 0.55).sin();
            let height = 4. + level.max(idle) * 18.;
            div().w(px(3.)).h(px(height)).rounded_full().bg(rgb(color::FOREGROUND))
        }))
    }

    /// The brand mark: five still bars, as on the resting capsule.
    fn mark(fill: u32) -> impl IntoElement {
        div().flex().items_center().gap(px(2.)).children([4.0, 8.0, 12.0, 8.0, 4.0].map(move |height| {
            div().w(px(2.)).h(px(height)).rounded_full().bg(rgb(fill))
        }))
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

    fn render_idle(&self, cx: &mut Context<Self>) -> AnyElement {
        let notice = self.notice.clone().map(|notice| {
            div()
                .opacity(notice.opacity())
                .w(px(440.))
                .p(px(12.))
                .flex()
                .flex_col()
                .gap(px(10.))
                .rounded(px(12.))
                .bg(rgb(color::BACKGROUND))
                .border_1()
                .border_color(rgba(color::BORDER))
                .text_size(px(12.))
                .line_height(px(18.))
                .text_color(rgb(color::MUTED_FG))
                .child(notice.text)
                .children(notice.action.map(|(label, url)| {
                    div()
                        .flex()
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
                                .on_click(move |_, _, cx| cx.open_url(url)),
                        )
                        .child(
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
                                .child("Plus tard")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.notice = None;
                                    cx.notify();
                                })),
                        )
                }))
        });

        let devices = self.devices.as_ref().map(|list| self.render_devices(list, cx));
        let pill = self.render_capsule(self.capsule_progress(), cx);

        div()
            .id("idle")
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_end()
            .gap(px(6.))
            .children(notice)
            .children(devices)
            .child(pill)
            .into_any_element()
    }

    /// Which microphone to use: « Automatique » first, then those connected.
    fn render_devices(&self, list: &[Microphone], cx: &mut Context<Self>) -> AnyElement {
        let wanted = self.meter.wanted();
        let used = audio::choose(list, &wanted);
        // The wanted one may be unplugged: nothing but « Automatique » applies then.
        let picked = used.filter(|at| !wanted.is_empty() && list[*at].name.to_lowercase().contains(&wanted.to_lowercase()));
        let auto = match used {
            Some(at) if picked.is_none() => format!("En ce moment : {}", list[at].name),
            _ => "Un micro USB s'il est branché, sinon celui de Windows".to_string(),
        };
        let rows = std::iter::once((String::new(), "Automatique".to_string(), auto, picked.is_none())).chain(
            list.iter().enumerate().map(|(at, microphone)| {
                let effect = match microphone.kind {
                    Kind::Usb => "USB : tes écouteurs gardent leur bon son",
                    Kind::Wireless => "Bluetooth : le son des écouteurs s'étouffe pendant la dictée",
                    Kind::Other => "Branché au PC",
                };
                (microphone.name.clone(), microphone.name.clone(), effect.to_string(), picked == Some(at))
            }),
        );
        let line = || div().overflow_hidden().whitespace_nowrap().text_ellipsis();
        div()
            .w(px(440.))
            .p(px(6.))
            .flex()
            .flex_col()
            .rounded(px(12.))
            .bg(rgb(color::BACKGROUND))
            .border_1()
            .border_color(rgba(color::BORDER))
            .children(rows.enumerate().map(|(at, (name, title, detail, on))| {
                div()
                    .id(ElementId::Name(format!("device-{at}").into()))
                    .h(px(ROW_H))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .rounded(px(8.))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgba(color::SECONDARY)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(line().text_size(px(12.5)).text_color(rgb(color::FOREGROUND)).child(title))
                            .child(line().text_size(px(11.)).text_color(rgb(color::MUTED_FG)).child(detail)),
                    )
                    .children(on.then(|| {
                        svg().path(ICON_CHECK).flex_none().size(px(14.)).text_color(rgb(color::ACCENT))
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| this.pick_device(&name, cx)))
            }))
            .into_any_element()
    }

    /// The idle capsule at progress `p` (0 resting, 1 open). Every property
    /// derives from `p`, so expand, fold and interruptions all stay smooth.
    fn render_capsule(&self, p: f32, cx: &mut Context<Self>) -> AnyElement {
        let mark = 1.0 - slice(p, 0.0, 0.3);
        let mic = slice(p, 0.15, 0.6);
        let keys = slice(p, 0.35, 0.85);
        let keyboard = slice(p, 0.5, 1.0);

        let mut shell = div()
            .relative()
            .w(px(lerp(REST_W, PILL_W, p)))
            .h(px(lerp(REST_H, PILL_H, p)))
            // Expanded and resting share a vertical centre: no jump.
            .mb(px(lerp((PILL_H - REST_H) / 2., 0., p)))
            .px(px(lerp(3., 5., p)))
            .flex()
            .items_center()
            .gap(px(lerp(0., 8., p)))
            .overflow_hidden()
            .rounded_full()
            .bg(self.tint(color::PILL))
            .child(self.glass(PILL_H / 2.))
            .border_1()
            .border_color(rgba(color::EDGE))
            .cursor_move()
            .on_mouse_down(MouseButton::Left, self.drag());

        if mark > 0.0 {
            shell = shell.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(3.))
                    .opacity(mark)
                    .children([4.0, 8.0, 12.0, 8.0, 4.0].map(|height| {
                        div().w(px(2.)).h(px(height)).rounded_full().bg(rgb(color::MUTED_FG))
                    })),
            );
        }
        if mic > 0.0 {
            let size = lerp(18., 32., mic);
            shell = shell
                .child(div().flex_none().opacity(mic).child(Self::icon_button_sized(
                    "mic",
                    ICON_MIC,
                    true,
                    size,
                    cx.listener(|this, _, _, cx| this.start_listening(cx)),
                )))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .gap(px(3.))
                        .items_center()
                        .whitespace_nowrap()
                        .text_size(px(11.5))
                        .text_color(rgb(color::FOREGROUND))
                        .opacity(keys)
                        .children(self.dictate.iter().flat_map(|(_, keys)| Self::shortcut("Dicter", keys)))
                        .child(div().w(px(9.)))
                        .children(self.ask.iter().flat_map(|(_, keys)| Self::shortcut("Demander", keys))),
                )
                .child(div().flex_none().opacity(keyboard).child(Self::icon_button_sized(
                    "devices",
                    ICON_DEVICES,
                    false,
                    lerp(18., 32., keyboard),
                    cx.listener(|this, _, _, cx| this.open_devices(cx)),
                )))
                .child(div().flex_none().opacity(keyboard).child(Self::icon_button_sized(
                    "type",
                    ICON_KEYBOARD,
                    false,
                    lerp(18., 32., keyboard),
                    cx.listener(|this, _, window, cx| this.start_typing(window, cx)),
                )));
        }
        shell.into_any_element()
    }

    fn render_listening(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let dictation = self.mode == Some(Mode::Dictation);
        let live = self.meter.live();
        let hint = match (live, self.hands_free) {
            (false, _) => "Le micro démarre…",
            (true, true) => "Parle, puis réappuie",
            (true, false) if dictation => "Dicte…",
            (true, false) => "Demande…",
        };
        let heard = if self.heard.is_empty() { hint.to_string() } else { tail(&self.heard, 24) };
        self.pill(470.)
            .child(Self::icon_button("cancel", ICON_X, false, cx.listener(|this, _, _, cx| this.cancel(cx))))
            .child(div().size(px(8.)).flex_none().rounded_full().bg(rgb(if !live {
                color::MUTED_FG
            } else if dictation {
                color::ACCENT
            } else {
                color::DESTRUCTIVE
            })))
            // No bars before the sound: moving bars would say "speak now".
            .children(live.then(|| self.bars()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_color(rgb(if self.heard.is_empty() { color::MUTED_FG } else { color::FOREGROUND }))
                    .child(heard),
            )
            .child(self.engine())
            .child(Self::icon_button(
                "stop",
                ICON_STOP,
                true,
                cx.listener(|this, _, _, cx| this.stop_listening(cx)),
            ))
    }

    /// Speech being transcribed, before there is a question to show.
    fn render_thinking(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let line = div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap();
        let line = if self.heard.is_empty() {
            line.child(self.shimmer("Transcription…"))
        } else {
            line.child(tail(&self.heard, 40))
        };
        self.pill(400.)
            .child(Self::icon_button("cancel", ICON_X, false, cx.listener(|this, _, _, cx| this.cancel(cx))))
            .child(self.live_mark())
            .child(line)
            .child(div().pr(px(8.)).child(self.engine()))
    }

    /// Who turns the voice into text: our own server, or Windows' online one.
    fn engine(&self) -> impl IntoElement {
        Self::kbd(if self.mode.is_some() { "Local" } else { "En ligne" })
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
        match self.phase {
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
        let t = self.frame as f32 * 0.24;
        div().flex().flex_none().items_center().gap(px(2.)).h(px(14.)).children((0..5).map(move |i| {
            let wave = 0.5 + 0.5 * (t - i as f32 * 0.9).sin();
            div().w(px(2.)).h(px(4. + 9. * wave)).rounded_full().bg(rgb(color::ACCENT))
        }))
    }

    /// A label with a glint of accent sweeping across it.
    fn shimmer(&self, label: &'static str) -> impl IntoElement {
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
        StyledText::new(label).with_highlights(runs)
    }

    /// Text in `text_color` where `code` between backticks is shown as a chip.
    fn rich(text: &str, text_color: u32) -> StyledText {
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

    fn text_button(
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
            .child(div().text_size(px(14.)).line_height(px(22.)).child(Self::rich(&reply.text, color::FOREGROUND)))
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
                            .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(source.title.clone()))
                            .on_click(move |_, _, cx| cx.open_url(&url))
                    },
                ))
            }))
            .into_any_element()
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
                            if self.copied { "Copiée" } else { "Copier la commande" },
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
                        "Réessayer",
                        failure.command.is_none(),
                        cx.listener(|this, _, window, cx| this.retry(window, cx)),
                    ))
            }))
            .into_any_element()
    }

    /// The floating input: what you say or type on top, controls underneath.
    fn render_composer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let line = div().h(px(34.)).px(px(6.)).flex().items_center().gap(px(10.)).text_size(px(13.));
        let line = match self.phase {
            Phase::Listening => line
                .child(div().size(px(8.)).flex_none().rounded_full().bg(rgb(color::DESTRUCTIVE)))
                .child(self.bars())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_color(rgb(if self.heard.is_empty() { color::MUTED_FG } else { color::FOREGROUND }))
                        .child(match self.heard.as_str() {
                            "" if self.meter.live() => "Demande…".to_string(),
                            "" => "Le micro démarre…".to_string(),
                            heard => heard.to_string(),
                        }),
                ),
            Phase::Thinking => {
                line.px(px(8.)).text_color(rgb(color::MUTED_FG)).child(Self::kbd("Échap")).child("pour annuler")
            }
            _ => line.px(px(0.)).child(div().flex_1().child(Input::new(&self.input).appearance(false))),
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
                    .gap(px(12.))
                    .pl(px(2.))
                    .text_size(px(11.5))
                    .child(
                        div()
                            .px(px(10.))
                            .h(px(26.))
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .rounded_full()
                            .border_1()
                            .border_color(rgba(color::BORDER))
                            .child(div().size(px(6.)).rounded_full().bg(rgb(color::ACCENT)))
                            .child(MODEL_LABEL),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .text_color(rgb(color::MUTED_FG))
                            .child(svg().path(ICON_GLOBE).size(px(12.)).text_color(rgb(color::MUTED_FG)))
                            .child("Web"),
                    )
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
                    Ok(reply) => self.render_reply(i, reply),
                    Err(failure) => self.render_failure(i, failure, cx),
                };
                div().flex().flex_col().flex_none().gap(px(14.)).child(Self::bubble(&turn.question)).child(body)
            })
            .collect();

        let status = (self.phase == Phase::Thinking).then(|| {
            let seconds = format!("{:.1} s", self.asked_at.elapsed().as_secs_f32()).replace('.', ",");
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
                .child(self.shimmer(if self.pending.is_some() { "Claude prépare ta réponse" } else { "Transcription" }))
        });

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
                    .child(Self::icon_button_sized(
                        "close",
                        ICON_X,
                        false,
                        28.,
                        cx.listener(|this, _, _, cx| this.close(cx)),
                    )),
            )
            .child(
                div()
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
                    .children(self.pending.as_deref().map(|q| Self::bubble(q).flex_none())),
            )
            .child(
                div()
                    .flex_none()
                    .px(px(10.))
                    .pb(px(10.))
                    .children(status)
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
            match self.phase {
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
                    if this.pending.is_some() {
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
    use super::{Duration, Instant, Notice, no_microphone, tail};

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
    fn long_speech_shows_its_end() {
        assert_eq!(tail("Bonjour Chloé", 24), "Bonjour Chloé");
        assert_eq!(tail("on déploie demain matin avec Chloé", 18), "…matin avec Chloé");
        assert_eq!(tail("anticonstitutionnellement", 5), "…ement");
    }
}
