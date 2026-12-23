//! Notchvox's ordinary window: the conversations (`chat.rs`), every setting, and a
//! Diagnostic page that follows the last dictation step by step. The island keeps
//! the state; this shows it.
//!
//! The look follows Monocode's native app (MIT, github.com/hardbeat920/monocode):
//! - Windows blurs the desktop behind the window, each area tints it more or less;
//! - one ink, at several strengths, instead of a set of greys (`ink`);
//! - no Windows title bar, only its buttons;
//! - settings in groups, split by hairlines.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use gpui_kit::component::input::{Input, InputEvent, InputState, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::agent::{self, ASSISTANTS, State};
use crate::audio::Meter;
use crate::cloud::{Cloud, PROVIDERS};
use crate::config::{self, Config};
use crate::i18n::{self, LANGUAGES};
use crate::island::{Action, Aside, Choice, Island, Settings, color};
use crate::journal::{self, Dictation, seconds};
use crate::keys;
use crate::t;
use crate::win::{self, Hwnd};
use crate::{crash, history, places, startup, update, viewer};

// Next to this file, not in a folder of its own.
#[path = "chat.rs"]
mod chat;
use chat::Chat;
#[path = "brief_page.rs"]
mod brief_page;
pub use chat::demo_talks;

/// A panel one carries around, not a place to go to. It can still be made as large as
/// the screen.
const SIZE: (f32, f32) = (500.0, 620.0);
/// Narrow enough to sit beside another app.
const MIN_SIZE: (f32, f32) = (380.0, 420.0);
const SIDE_W: f32 = 248.0;
/// Narrower than this, the side hides behind a button.
const WIDE: f32 = 760.0;
/// A line of settings longer than this is hard to follow.
const PAGE_W: f32 = 760.0;
const TITLE_H: f32 = 40.0;
/// More choices than this do not fit side by side: they unfold from a button.
const FEW: usize = 6;

/// The side is the same glass, in the shade.
const SHADE: u32 = 0x00000033;
/// Over the page, nothing may show through.
const SIDE_ALONE: u32 = 0x211f28;
/// The time the side takes to open or close.
const SLIDE: Duration = Duration::from_millis(200);

/// Text, icons, edges and fills are all this one colour, more or less strong.
fn ink(strength: f32) -> Rgba {
    Rgba { a: strength, ..rgb(color::FOREGROUND) }
}
/// The strengths that come back: details, edges, hairlines, hover, a group.
const DETAIL: f32 = 0.5;
const EDGE: f32 = 0.1;
const HAIRLINE: f32 = 0.06;
const HOVER: f32 = 0.06;
const GROUP: f32 = 0.03;
const LEVELS: usize = 32;

#[derive(Clone, Copy, PartialEq)]
pub enum Page {
    Talk,
    /// A task being prepared for an agent.
    Brief,
    Settings,
    Diagnostic,
    /// The first launch.
    Welcome,
}

/// The settings come in parts, one page each: in the side when the window is wide, in
/// tabs above the page when it is a small panel.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Part {
    General,
    Voice,
    Assistant,
    Keys,
    Privacy,
}

impl Part {
    const ALL: [Part; 5] = [Part::General, Part::Voice, Part::Assistant, Part::Keys, Part::Privacy];

    fn name(self) -> &'static str {
        match self {
            Part::General => t!("settings.general"),
            Part::Voice => t!("settings.voice"),
            Part::Assistant => t!("settings.assistant"),
            Part::Keys => t!("settings.keys"),
            Part::Privacy => t!("window.privacy"),
        }
    }

    /// In a tab, where room is short.
    fn short_name(self) -> &'static str {
        match self {
            Part::Keys => t!("settings.keys_short"),
            part => part.name(),
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Part::General => "icons/sliders-horizontal.svg",
            Part::Voice => "icons/mic.svg",
            Part::Assistant => "icons/sparkles.svg",
            Part::Keys => "icons/keyboard.svg",
            Part::Privacy => "icons/lock.svg",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Part::General => "part-general",
            Part::Voice => "part-voice",
            Part::Assistant => "part-assistant",
            Part::Keys => "part-keys",
            Part::Privacy => "part-privacy",
        }
    }
}

pub fn open(
    island: WeakEntity<Island>,
    page: Page,
    talk: Option<String>,
    cx: &mut App,
) -> Task<gpui_kit::Result<(AnyWindowHandle, Entity<Control>)>> {
    let options = WindowOptions {
        window_bounds: Some(bounds(&island, cx)),
        window_min_size: Some(size(px(MIN_SIZE.0), px(MIN_SIZE.1))),
        titlebar: Some(TitlebarOptions {
            title: Some("Notchvox".into()),
            // Ours: see `title_bar`.
            appears_transparent: true,
            ..Default::default()
        }),
        window_background: win::background(),
        // A demo is looked at by a script: it must not take the keyboard from someone typing.
        focus: std::env::var_os("NOTCHVOX_DEMO").is_none(),
        app_id: Some("notchvox".into()),
        ..Default::default()
    };
    gpui_kit::open_window(options, cx, move |window, cx| cx.new(|cx| Control::new(island, page, talk, window, cx)))
}

/// Where it was left, unless its screen is gone. Else beside the bar.
fn bounds(island: &WeakEntity<Island>, cx: &App) -> WindowBounds {
    if let Some([x, y, w, h]) = places::read().panel {
        let bounds = Bounds { origin: point(px(x), px(y)), size: size(px(w), px(h)) };
        // Enough of its top to take hold of it.
        let handle = bounds.origin + point(bounds.size.width / 2., px(TITLE_H / 2.));
        if cx.displays().iter().any(|display| display.bounds().contains(&handle)) {
            return WindowBounds::Windowed(bounds);
        }
    }
    let demo = std::env::var("NOTCHVOX_DEMO").unwrap_or_default();
    let wanted = if demo.ends_with("-wide") { (1200.0, 768.0) } else { SIZE };
    let Some(room) = cx.primary_display().map(|display| display.visible_bounds()) else {
        return WindowBounds::centered(None, size(px(wanted.0), px(wanted.1)), cx);
    };
    let fits = size(px(wanted.0).min(room.size.width * 0.94), px(wanted.1).min(room.size.height * 0.94));
    let top = island.upgrade().is_none_or(|i| matches!(i.read(cx).voice().config().bar.as_str(), "top" | "hidden"));
    let y = if top { room.top() + px(64.) } else { room.bottom() - fits.height - px(76.) };
    let origin = point(room.center().x - fits.width / 2., y.max(room.top()));
    WindowBounds::Windowed(Bounds { origin, size: fits })
}

pub struct Control {
    island: WeakEntity<Island>,
    page: Page,
    /// The part of the settings in sight.
    part: Part,
    settings: Settings,
    key_input: Entity<InputState>,
    /// The microphone test, while it runs.
    test: Option<Meter>,
    levels: VecDeque<f32>,
    copied: bool,
    /// The long list of models is unfolded.
    models_open: bool,
    ticks: u32,
    chat: Chat,
    /// The prompt being read, the search it comes from, and whether it was copied.
    brief_field: Entity<TextareaState>,
    /// The search and the model whose text is in the field.
    brief_shown: Option<(u64, &'static str)>,
    brief_copied: bool,
    /// The side is shown over the page, when the window is narrow.
    list_open: bool,
    /// It is shown beside the page, when the window is wide.
    side_open: bool,
    /// When it last began to open or close.
    side_moved: Option<Instant>,
    /// The user wants it above the other windows, while it is small.
    pinned: bool,
    /// It is, as far as Windows knows.
    on_top: bool,
    /// « Tout effacer » was clicked once.
    erasing_all: bool,
    /// Notchvox opens at sign-in, as the registry said when last read.
    starts_with_windows: bool,
    /// It has the keyboard.
    active: bool,
    /// Its place, and the one that was kept.
    place: [f32; 4],
    kept: [f32; 4],
}

impl Control {
    fn new(
        island: WeakEntity<Island>,
        page: Page,
        talk: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        if let Some(hwnd) = Hwnd::from_window(window) {
            hwnd.dress();
        }
        let key_input = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder(t!("key.paste")));
        cx.subscribe_in(&key_input, window, |this, _, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.submit_key(window, cx);
            }
        })
        .detach();
        cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(50)).await;
                if this.update_in(cx, |control, window, cx| control.tick(window, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let chat = Chat::new(talk, window, cx);
        let control = Self {
            island,
            page,
            // `NOTCHVOX_DEMO=window-privacy` or `window-keys` shows that part, to check it without clicking.
            part: match std::env::var("NOTCHVOX_DEMO").as_deref() {
                Ok("window-privacy") => Part::Privacy,
                Ok("window-assistant") => Part::Assistant,
                Ok("window-keys") => Part::Keys,
                _ => Part::General,
            },
            settings: Settings::new(vec![], [false; PROVIDERS.len()]),
            key_input,
            test: None,
            levels: VecDeque::from(vec![0.0; LEVELS]),
            copied: false,
            models_open: false,
            ticks: 0,
            chat,
            brief_field: brief_page::field(window, cx),
            brief_shown: None,
            brief_copied: false,
            list_open: false,
            side_open: !places::read().side_closed,
            side_moved: None,
            pinned: !places::read().unpinned,
            on_top: false,
            erasing_all: false,
            starts_with_windows: startup::is_on(),
            active: false,
            place: [0.0; 4],
            kept: [0.0; 4],
        };
        if page == Page::Talk {
            control.focus_question(window, cx);
        }
        control
    }

    /// Shows that page, of a window that was already open.
    pub fn go_to(&mut self, page: Page, talk: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        match page {
            // A conversation in progress stays, unless another one is named.
            Page::Talk if talk.is_some() || self.page != Page::Talk => {
                let talk = talk.unwrap_or_else(|| self.chat.talk().to_string());
                self.show_talk(Some(talk), window, cx);
            }
            Page::Talk => self.focus_question(window, cx),
            page => self.show(page, cx),
        }
    }

    /// A question is half written, or a key.
    pub fn is_writing(&self, cx: &App) -> bool {
        self.settings.entering.is_some() || self.chat.is_writing(cx)
    }

    /// What is said while it is in front is for the conversation.
    pub fn listens(&self) -> bool {
        self.active && self.page == Page::Talk
    }

    /// Remembers where the user leaves it, once it has stopped moving.
    fn keep_place(&mut self, window: &Window) {
        let WindowBounds::Windowed(bounds) = window.window_bounds() else { return };
        let (at, size) = (bounds.origin, bounds.size);
        let place = [at.x, at.y, size.width, size.height].map(f32::from);
        if self.kept == [0.0; 4] {
            self.kept = place;
        }
        if place == self.place && place != self.kept {
            self.kept = place;
            std::thread::spawn(move || places::change(|places| places.panel = Some(place)));
        }
        self.place = place;
    }

    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Microphones come and go: look again every 2 seconds.
        if self.ticks.is_multiple_of(40) {
            let read = cx.background_spawn(async { Settings::read() });
            cx.spawn(async move |this, cx| {
                let new = read.await;
                let _ = this.update(cx, |control, cx| {
                    (control.settings.microphones, control.settings.keys) = (new.microphones, new.keys);
                    cx.notify();
                });
            })
            .detach();
        }
        self.ticks = self.ticks.wrapping_add(1);
        self.active = window.is_window_active();
        if self.ticks.is_multiple_of(10) {
            self.keep_place(window);
        }
        let on_top = self.pinned && !Self::is_wide(window);
        if on_top != self.on_top
            && let Some(hwnd) = Hwnd::from_window(window)
        {
            self.on_top = on_top;
            hwnd.keep_on_top(on_top);
        }
        let moved = self.follow_talk(window, cx);
        self.follow_brief(window, cx);
        if let Some(test) = &self.test {
            self.levels.pop_front();
            self.levels.push_back(test.level());
            if test.failed() {
                self.test = None;
                self.settings.message = Some(t!("test.mute").into());
            }
            cx.notify();
        } else if moved || self.ticks.is_multiple_of(10) {
            cx.notify();
        }
    }

    fn show(&mut self, page: Page, cx: &mut Context<Self>) {
        self.page = page;
        (self.list_open, self.erasing_all) = (false, false);
        // It may have changed in Task Manager meanwhile.
        self.starts_with_windows = startup::is_on();
        self.stop_test();
        cx.notify();
    }

    fn stop_test(&mut self) {
        if let Some(test) = self.test.take() {
            test.stop();
        }
        self.levels = VecDeque::from(vec![0.0; LEVELS]);
    }

    fn toggle_test(&mut self, cx: &mut Context<Self>) {
        if self.test.is_some() {
            self.stop_test();
        } else if let Some(island) = self.island.upgrade() {
            let microphone = island.read(cx).microphone_wanted();
            let meter = Meter::new(&Config { microphone, keep_mic_open: false, ..Config::default() });
            meter.start();
            self.settings.message = None;
            self.test = Some(meter);
        }
        cx.notify();
    }

    fn pick(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        (self.settings.entering, self.settings.message) = (None, None);
        if matches!(action, Action::Model(_) | Action::Assistant(_)) {
            self.models_open = false;
        }
        match action {
            Action::EnterKey(at) => self.enter_key(at, window, cx),
            action => {
                let translated = matches!(action, Action::Language(_));
                // The test follows the microphone.
                let testing = matches!(action, Action::Microphone(_)) && self.test.is_some();
                let _ = self.island.update(cx, |island, cx| {
                    island.apply(action);
                    cx.notify();
                });
                if translated {
                    self.translate(window, cx);
                }
                if testing {
                    self.stop_test();
                    self.toggle_test(cx);
                }
            }
        }
        cx.notify();
    }

    /// The fields keep their hint, and the lists of models their sentences.
    fn translate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.key_input.update(cx, |input, cx| input.set_placeholder(t!("key.paste"), window, cx));
        self.chat.translate(window, cx);
        let _ = self.island.update(cx, |island, cx| island.look_for_assistants(cx));
    }

    fn enter_key(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        (self.settings.entering, self.settings.message) = (Some(at), None);
        self.key_input.update(cx, |s, cx| s.set_value("", window, cx));
        self.mask_key(true, window, cx);
        let handle = self.key_input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    /// Hides the key being typed, or shows it.
    fn mask_key(&mut self, hidden: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.key_shown = !hidden;
        self.key_input.update(cx, |input, cx| input.set_masked(hidden, window, cx));
        cx.notify();
    }

    fn submit_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self.settings.entering.take() else { return };
        let provider = &PROVIDERS[at];
        let key = self.key_input.read(cx).value().trim().to_string();
        self.key_input.update(cx, |s, cx| s.set_value("", window, cx));
        cx.notify();
        if key.is_empty() {
            return;
        }
        self.settings.message = Some(t!("key.checking", name = provider.name));
        // Given for the answers, a key does not change who transcribes.
        let answers = self.page == Page::Settings && self.part == Part::Assistant;
        let check = cx.background_spawn(async move { Cloud::new(provider, &key).accept() });
        cx.spawn(async move |this, cx| {
            let result = check.await;
            let _ = this.update(cx, |control, cx| {
                control.settings.message = Some(match result {
                    Ok(()) => {
                        control.settings.keys[at] = true;
                        let _ = control.island.update(cx, |island, cx| {
                            if answers {
                                island.read_keys_again();
                            } else {
                                island.use_provider(provider.id);
                            }
                            island.look_for_assistants(cx);
                        });
                        if answers {
                            t!("key.ready_answers", name = provider.name)
                        } else {
                            t!("key.ready", name = provider.name)
                        }
                    }
                    Err(err) => t!("key.rejected", error = format_args!("{err:#}")),
                });
                cx.notify();
            });
        })
        .detach();
    }

    /// Opens a file of the settings folder, made of `start` when it is missing.
    fn open_file(name: &str, start: &str, cx: &mut App) {
        let path = config::dir().join(name);
        if !path.exists() {
            let made = std::fs::create_dir_all(config::dir()).and_then(|()| std::fs::write(&path, start));
            if let Err(err) = made {
                journal::note(t!("files.not_created", name = name, error = err));
                return;
            }
        }
        cx.open_with_system(&path);
    }

    /// Everything but what was said, to send to someone.
    fn report(&self, cx: &App) -> String {
        let mut report = format!("Notchvox {}\n", env!("CARGO_PKG_VERSION"));
        for (name, value) in self.state(cx) {
            report += &format!("{name} : {value}\n");
        }
        // When and where, not what it said: that may quote what was being handled.
        if let Some((when, place)) = crash::last() {
            report += &format!("{} : {when}, {place}\n", t!("diagnostic.crash"));
        }
        for (at, text) in journal::lines() {
            report += &format!("{at}  {text}\n");
        }
        report
    }

    /// What is in use right now.
    fn state(&self, cx: &App) -> Vec<(&'static str, String)> {
        let Some(island) = self.island.upgrade() else { return vec![] };
        let voice = island.read(cx).voice();
        let microphone = match journal::microphone() {
            Some((name, rate)) => format!("{name}, {} kHz", i18n::decimal((f64::from(rate) / 1000.0).to_string())),
            None => t!("diagnostic.unused").into(),
        };
        let on = if voice.server_ready() { t!("server.on") } else { t!("server.off") };
        let asking = island.read(cx).asking();
        let answers = asking.who.map_or(t!("diagnostic.nobody").into(), |at| {
            let (model, effort) = (asking.model_name(), asking.effort_name().to_lowercase());
            let effort = if effort.is_empty() { effort } else { t!("diagnostic.effort", effort = effort) };
            format!("{}, {model}{effort}", ASSISTANTS[at].name())
        });
        vec![
            (t!("diagnostic.last_microphone"), microphone),
            (t!("bar.transcribing"), voice.cloud().map_or(t!("server.yours").into(), |c| c.provider.name.into())),
            (t!("menu.answers"), answers),
            (t!("server.yours_title"), format!("{on}, {}", voice.config().server_url)),
        ]
    }

    // ---------------------------------------------------------------- render

    /// Across the page: the place to drag the window by, and Windows' buttons.
    fn title_bar(&self, wide: bool, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let button = |id: &'static str, icon: &'static str, area: WindowControlArea| {
            let close = area == WindowControlArea::Close;
            div()
                .id(id)
                .group(id)
                .w(px(46.))
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .hover(move |s| s.bg(if close { rgb(0xc42b1c) } else { ink(HOVER) }))
                .child(svg().path(icon).size(px(14.)).text_color(ink(0.7)))
                // Windows itself handles these areas, snap layouts included.
                .window_control_area(area)
        };
        let middle = if window.is_maximized() { "icons/window-restore.svg" } else { "icons/window-maximize.svg" };
        // The side says it when it is there.
        let beside = wide && self.side_open;
        let title = match self.page {
            Page::Talk => self.talk_title(),
            Page::Brief => t!("brief.title").to_string(),
            Page::Settings => t!("bar.settings").to_string(),
            Page::Diagnostic => t!("window.diagnostic").to_string(),
            Page::Welcome => "Notchvox".to_string(),
        };
        let title = if title.is_empty() && !beside { "Notchvox".to_string() } else { title };
        let update = (!beside).then(|| self.update_button(true, cx)).flatten();
        let shortcut = |id: &'static str, icon: &'static str, page: Page| {
            Self::title_button(id, icon).on_click(cx.listener(move |this, _, window, cx| match page {
                Page::Talk => this.show_talk(None, window, cx),
                page => this.show(page, cx),
            }))
        };
        let shortcuts = (!beside).then(|| {
            div()
                .h_full()
                .pr(px(2.))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(2.))
                .child(shortcut("new", "icons/square-pen.svg", Page::Talk))
                .child(shortcut("settings", "icons/settings-2.svg", Page::Settings))
        });
        // Small, it is a panel: a pin and a cross. Large, a window like the others.
        let pin = if self.pinned { "icons/pin.svg" } else { "icons/pin-off.svg" };
        let pin = Self::title_button("pin", pin).when(self.pinned, |s| s.bg(ink(0.08))).on_click(cx.listener(
            |this, _, _, cx| {
                this.pinned = !this.pinned;
                let unpinned = !this.pinned;
                std::thread::spawn(move || places::change(|places| places.unpinned = unpinned));
                cx.notify();
            },
        ));
        let ends = if wide {
            div()
                .h_full()
                .flex()
                .flex_none()
                .child(button("minimize", "icons/window-minimize.svg", WindowControlArea::Min))
                .child(button("maximize", middle, WindowControlArea::Max))
                .child(button("close", "icons/window-close.svg", WindowControlArea::Close))
        } else {
            let ends = div().h_full().pr(px(8.)).flex().flex_none().items_center().gap(px(2.));
            ends.child(pin).child(viewer::close_button())
        };
        div()
            .h(px(TITLE_H))
            .flex_none()
            .flex()
            .children(
                (!beside)
                    .then(|| div().h_full().pl(px(8.)).flex().flex_none().items_center().child(self.side_button(cx))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .pl(px(if beside { 20. } else { 8. }))
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .text_size(px(12.5))
                    .text_color(ink(0.66))
                    .children((!beside).then(|| Island::mark(color::MUTED_FG)))
                    .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(title))
                    .window_control_area(WindowControlArea::Drag),
            )
            .children(update.map(|button| div().h_full().px(px(6.)).flex().flex_none().items_center().child(button)))
            .children(shortcuts)
            .child(ends)
    }

    /// The parts of the settings, and the diagnostic, side by side; they scroll sideways
    /// when the panel is very narrow.
    fn tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = |id: &'static str, name: &'static str, here: bool| {
            div()
                .id(id)
                .h(px(28.))
                .px(px(10.))
                .flex()
                .flex_none()
                .items_center()
                .rounded(px(7.))
                .cursor_pointer()
                .text_size(px(12.5))
                .text_color(ink(if here { 1. } else { 0.66 }))
                .when(here, |s| s.bg(ink(EDGE)))
                .when(!here, |s| s.hover(|s| s.bg(ink(HOVER))))
                .child(name)
        };
        let parts = Part::ALL.map(|part| {
            tab(part.id(), part.short_name(), self.page == Page::Settings && self.part == part)
                .on_click(cx.listener(move |this, _, _, cx| this.show_part(part, cx)))
        });
        let diagnostic = tab("part-diagnostic", t!("window.diagnostic"), self.page == Page::Diagnostic)
            .on_click(cx.listener(|this, _, _, cx| this.show(Page::Diagnostic, cx)));
        div()
            .id("tabs")
            .flex_none()
            .px(px(14.))
            .pb(px(8.))
            .flex()
            .gap(px(2.))
            .overflow_x_scroll()
            .border_b_1()
            .border_color(ink(HAIRLINE))
            .children(parts)
            .child(diagnostic)
    }

    fn title_button(id: &'static str, icon: &'static str) -> Stateful<Div> {
        div()
            .id(id)
            .size(px(30.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            .cursor_pointer()
            .hover(|s| s.bg(ink(0.08)))
            .child(svg().path(icon).size(px(16.)).text_color(ink(0.66)))
    }

    /// At the same place whether the side is open or not.
    fn side_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        Self::title_button("side", "icons/panel-left.svg")
            .on_click(cx.listener(|this, _, window, cx| this.toggle_side(window, cx)))
    }

    pub(self) fn is_wide(window: &Window) -> bool {
        f32::from(window.viewport_size().width) >= WIDE
    }

    fn toggle_side(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if Self::is_wide(window) {
            self.side_open = !self.side_open;
            let closed = !self.side_open;
            std::thread::spawn(move || places::change(|places| places.side_closed = closed));
        } else {
            self.list_open = !self.list_open;
        }
        self.side_moved = (!cx.reduce_motion()).then(Instant::now);
        cx.notify();
    }

    /// How much of the side is out, from 0 to 1.
    fn side_out(&self, wide: bool) -> f32 {
        let open = if wide { self.side_open } else { self.list_open };
        let time = self.side_moved.map_or(1.0, |at| at.elapsed().as_secs_f32() / SLIDE.as_secs_f32()).min(1.0);
        // Fast, then gently to its place.
        let gone = (1.0 - time).powi(4);
        if open { 1.0 - gone } else { gone }
    }

    /// A line of the side: a page, or a part of the settings.
    fn side_item(id: &'static str, name: &'static str, icon: &'static str, here: bool) -> Stateful<Div> {
        div()
            .id(id)
            .h(px(32.))
            .px(px(10.))
            .flex()
            .items_center()
            .gap(px(10.))
            .rounded(px(8.))
            .flex_none()
            .cursor_pointer()
            .text_color(ink(if here { 1. } else { 0.72 }))
            .when(here, |s| s.bg(ink(EDGE)))
            .when(!here, |s| s.hover(|s| s.bg(ink(HOVER))))
            .child(svg().path(icon).flex_none().size(px(15.)).text_color(ink(if here { 0.9 } else { DETAIL })))
            .child(name)
    }

    /// In the settings, the side lists their parts instead of the conversations.
    fn in_settings(&self) -> bool {
        matches!(self.page, Page::Settings | Page::Diagnostic)
    }

    fn show_part(&mut self, part: Part, cx: &mut Context<Self>) {
        self.part = part;
        self.list_open = false;
        // The field for a key is on two parts: it does not follow from one to the other.
        (self.settings.entering, self.settings.message) = (None, None);
        self.show(Page::Settings, cx);
    }

    fn side(&self, wide: bool, cx: &mut Context<Self>) -> Div {
        let (talks, closer) = (self.talk_list(cx), self.side_button(cx));
        let item = |name: &'static str, icon: &'static str, page: Page| {
            let here = self.page == page && (page != Page::Talk || self.chat.is_new());
            Self::side_item(name, name, icon, here).on_click(cx.listener(move |this, _, window, cx| match page {
                Page::Talk => this.show_talk(None, window, cx),
                page => this.show(page, cx),
            }))
        };
        let brand = div()
            .h(px(TITLE_H))
            // The button stays where it is when the side closes.
            .ml(px(-2.))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .child(closer)
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .text_size(px(12.5))
                    .text_color(ink(0.66))
                    .child(Island::mark(color::MUTED_FG))
                    .child("Notchvox")
                    .window_control_area(WindowControlArea::Drag),
            );
        let side = div()
            .w(px(SIDE_W))
            .flex_none()
            .h_full()
            .px(px(10.))
            .pb(px(10.))
            .flex()
            .flex_col()
            .bg(if wide { rgba(SHADE) } else { rgb(SIDE_ALONE) })
            .border_r_1()
            .border_color(ink(HAIRLINE))
            .children(wide.then_some(brand))
            .child(div().h(px(6.)).flex_none());
        if self.in_settings() {
            let back = Self::side_item("back", t!("talk.list"), "icons/arrow-left.svg", false)
                .on_click(cx.listener(|this, _, window, cx| this.show_talk(None, window, cx)));
            let parts = Part::ALL.map(|part| {
                let here = self.page == Page::Settings && self.part == part;
                Self::side_item(part.id(), part.name(), part.icon(), here)
                    .on_click(cx.listener(move |this, _, _, cx| this.show_part(part, cx)))
            });
            return side
                .child(back)
                .child(Self::quiet(t!("bar.settings")).px(px(10.)).pt(px(14.)).pb(px(6.)))
                .children(parts)
                .child(div().flex_1())
                .child(item(t!("window.diagnostic"), "icons/activity.svg", Page::Diagnostic))
                .child(Self::version())
                .children(self.update_button(false, cx));
        }
        // The last one, while Notchvox runs.
        let prepared = self.island.upgrade().is_some_and(|island| island.read(cx).brief().is_some());
        side
            .child(item(t!("talk.new"), "icons/square-pen.svg", Page::Talk))
            .children(prepared.then(|| item(t!("brief.title"), "icons/list-checks.svg", Page::Brief)))
            .child(self.find_field())
            .child(talks)
            .child(div().h(px(8.)).flex_none())
            .child(item(t!("bar.settings"), "icons/settings-2.svg", Page::Settings))
            .child(item(t!("window.diagnostic"), "icons/activity.svg", Page::Diagnostic))
            .child(Self::version())
            .children(self.update_button(false, cx))
    }

    /// Of this program, at the foot of the side.
    fn version() -> Div {
        Self::quiet(t!("update.version", version = update::MINE)).flex_none().px(px(10.)).pt(px(6.))
    }

    /// The version, whether a newer one is out, and the way to know right now.
    fn version_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let look = cx.listener(|_, _: &ClickEvent, _, cx| {
            update::look_now();
            cx.notify();
        });
        let look = || Self::button("look", t!("update.look_now"), false, look).into_any_element();
        let button = self.update_button(true, cx).or_else(|| update::is_installed().then(look));
        Self::line()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().font_weight(FontWeight::MEDIUM).child(format!("Notchvox {}", update::MINE)))
                    .child(Self::quiet(update::says())),
            )
            .children(button)
            .into_any_element()
    }

    /// There only when a newer version is: at the foot of the side, or in the title bar
    /// while the side is out of sight.
    fn update_button(&self, small: bool, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = update::state();
        let label = Island::update_label()?;
        let loading = matches!(state, update::State::Loading(_));
        let icon = match state {
            update::State::Ready | update::State::Failed(_) => "icons/refresh-cw.svg",
            _ => "icons/cloud-download.svg",
        };
        let button = div()
            .id(if small { "update-small" } else { "update" })
            .flex()
            .flex_none()
            .items_center()
            .rounded_full()
            .bg(rgb(color::UPDATE))
            .text_color(gpui_kit::white())
            .font_weight(FontWeight::MEDIUM)
            .whitespace_nowrap()
            .map(|s| {
                if small {
                    s.h(px(24.)).px(px(10.)).gap(px(6.)).text_size(px(12.))
                } else {
                    s.h(px(34.)).mt(px(8.)).px(px(13.)).gap(px(9.))
                }
            })
            .map(|s| if loading { s } else { s.cursor_pointer().hover(|s| s.bg(rgb(color::UPDATE_OVER))) })
            .child(svg().path(icon).flex_none().size(px(if small { 14. } else { 16. })).text_color(gpui_kit::white()))
            .child(label)
            .children((!small && !loading).then(|| div().flex_1().flex().justify_end().child(update::version())))
            .on_click(cx.listener(|this, _, _, cx| {
                let _ = this.island.update(cx, |island, cx| island.update_now(cx));
                cx.notify();
            }));
        Some(button.into_any_element())
    }

    /// A titled group of lines, split by hairlines.
    fn group(title: &'static str, lines: Vec<AnyElement>) -> Div {
        let lines = lines
            .into_iter()
            .enumerate()
            .map(|(at, line)| div().when(at > 0, |s| s.border_t_1().border_color(ink(HAIRLINE))).child(line));
        Self::part(title).child(
            div()
                .flex()
                .flex_col()
                .overflow_hidden()
                .rounded(px(10.))
                .border_1()
                .border_color(ink(HAIRLINE))
                .bg(ink(GROUP))
                .children(lines),
        )
    }

    fn part(title: &'static str) -> Div {
        div().flex().flex_col().gap(px(8.)).child(
            div().pl(px(2.)).text_size(px(12.)).font_weight(FontWeight::MEDIUM).text_color(ink(DETAIL)).child(title),
        )
    }

    fn quiet(text: impl Into<SharedString>) -> Div {
        div().text_size(px(12.)).line_height(px(18.)).text_color(ink(DETAIL)).child(text.into())
    }

    /// A line of a group that is not a choice.
    fn line() -> Div {
        div().min_h(px(46.)).px(px(14.)).py(px(9.)).flex().items_center().gap(px(16.))
    }

    fn button(
        id: &'static str,
        label: &'static str,
        strong: bool,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        div()
            .id(id)
            .h(px(28.))
            .px(px(11.))
            .flex()
            .flex_none()
            .items_center()
            .rounded(px(7.))
            .border_1()
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .cursor_pointer()
            .map(|s| {
                if strong {
                    s.bg(ink(0.92)).border_color(ink(0.)).text_color(rgb(0x141414)).hover(|s| s.bg(ink(1.)))
                } else {
                    s.bg(ink(0.04)).border_color(ink(EDGE)).text_color(ink(0.9)).hover(|s| s.bg(ink(0.1)))
                }
            })
            .child(label)
            .on_click(on_click)
    }

    fn choice(&self, column: usize, at: usize, choice: Choice, cx: &mut Context<Self>) -> AnyElement {
        let mark = div().w(px(16.)).flex().flex_none().justify_center();
        let mark = match (choice.picked, choice.in_use) {
            (true, _) => mark.child(Island::small_mark(color::ACCENT)),
            (_, true) => mark.child(Island::small_mark(color::MUTED_FG)),
            _ => mark,
        };
        let action = choice.action;
        let aside = match choice.aside {
            Aside::Nothing | Aside::Project(_) => None,
            Aside::Text(text) => Some(Self::quiet(text).flex_none().into_any_element()),
            Aside::EditKey(provider) => Some(
                Self::button(
                    "edit-key",
                    t!("key.change"),
                    false,
                    cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.enter_key(provider, window, cx);
                    }),
                )
                .into_any_element(),
            ),
        };
        Self::line()
            .id(ElementId::Name(format!("choice-{column}-{at}").into()))
            .gap(px(12.))
            .cursor_pointer()
            .hover(|s| s.bg(ink(HOVER)))
            .child(mark)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(ink(if choice.dim { 0.6 } else { 1. }))
                            .child(choice.title),
                    )
                    .child(Self::quiet(choice.says)),
            )
            .children(aside)
            .on_click(cx.listener(move |this, _, window, cx| this.pick(action.clone(), window, cx)))
            .into_any_element()
    }

    /// Who writes the voice, with the field for a key; the microphones, with their test.
    fn voice_rows(&self, choices: [Vec<Choice>; 2], cx: &mut Context<Self>) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let [microphones, providers] = choices;
        let rows = |column, list: Vec<Choice>, cx: &mut Context<Self>| {
            list.into_iter().enumerate().map(|(at, c)| self.choice(column, at, c, cx)).collect::<Vec<_>>()
        };
        let mut microphones = rows(0, microphones, cx);
        let mut providers = rows(1, providers, cx);

        let testing = self.test.is_some();
        let ready = self.test.as_ref().is_some_and(Meter::live);
        let levels = || {
            div().flex().items_center().gap(px(2.)).h(px(24.)).children(
                self.levels
                    .iter()
                    .map(|level| div().w(px(3.)).h(px(3. + level * 21.)).rounded_full().bg(rgb(color::ACCENT))),
            )
        };
        let sound = match (testing, ready) {
            (true, true) => levels().into_any_element(),
            (true, false) => Self::quiet(t!("bar.starting")).into_any_element(),
            _ => Self::quiet(t!("test.hint")).into_any_element(),
        };
        microphones.push(
            Self::line()
                .pl(px(42.))
                .child(div().flex_1().child(sound))
                .child(Self::button(
                    "test",
                    if testing { t!("test.stop") } else { t!("test.start") },
                    false,
                    cx.listener(|this, _, _, cx| this.toggle_test(cx)),
                ))
                .into_any_element(),
        );

        providers.extend(self.key_field(cx));
        (microphones, providers)
    }

    /// The keys, for who answers: the same ones transcribe.
    fn key_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        const IDS: [&str; PROVIDERS.len()] = ["key-0", "key-1", "key-2"];
        let mut rows: Vec<_> = PROVIDERS
            .iter()
            .enumerate()
            .map(|(at, provider)| {
                let has_key = self.settings.keys[at];
                let says = match has_key {
                    true if keys::in_file(provider.variable).is_some() => t!("key.kept_in_file"),
                    true => t!("key.kept"),
                    false => t!("key.absent"),
                };
                Self::line()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().font_weight(FontWeight::MEDIUM).child(provider.name))
                            .child(Self::quiet(says)),
                    )
                    .child(Self::button(
                        IDS[at],
                        if has_key { t!("key.change") } else { t!("key.add") },
                        false,
                        cx.listener(move |this, _, window, cx| this.enter_key(at, window, cx)),
                    ))
                    .into_any_element()
            })
            .collect();
        rows.extend(self.key_field(cx));
        rows
    }

    /// The field for the key being given, and what became of the last one.
    fn key_field(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut rows = vec![];
        if let Some(at) = self.settings.entering {
            let provider = &PROVIDERS[at];
            let shown = self.settings.key_shown;
            rows.push(
                Self::line()
                    .pl(px(42.))
                    .gap(px(8.))
                    .child(Self::quiet(t!("key.of", name = provider.name)).flex_none())
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .items_center()
                            .px(px(4.))
                            .rounded(px(7.))
                            .bg(ink(0.04))
                            .border_1()
                            .border_color(ink(0.2))
                            .child(div().flex_1().min_w_0().child(Input::new(&self.key_input).appearance(false)))
                            .child(Island::eye(
                                shown,
                                cx.listener(move |this, _, window, cx| this.mask_key(shown, window, cx)),
                            )),
                    )
                    .child(Self::button(
                        "save-key",
                        t!("key.save"),
                        true,
                        cx.listener(|this, _, window, cx| this.submit_key(window, cx)),
                    ))
                    .into_any_element(),
            );
        }
        if let Some(text) = self.settings.message.clone() {
            let message = div().text_size(px(12.5)).text_color(rgb(color::WARNING)).child(text);
            rows.push(Self::line().pl(px(42.)).child(message).into_any_element());
        }
        rows
    }

    /// Each shortcut and its keys, or why it has none.
    fn shortcut_rows(
        shortcuts: impl IntoIterator<Item = (&'static str, Option<&'static [&'static str]>)>,
    ) -> Vec<AnyElement> {
        shortcuts
            .into_iter()
            .map(|(name, keys)| {
                let line = Self::line().child(div().flex_1().font_weight(FontWeight::MEDIUM).child(name));
                match keys {
                    Some(keys) => {
                        line.child(div().flex().gap(px(4.)).children(keys.iter().map(|key| Island::kbd(key))))
                    }
                    None => line.child(Self::quiet(t!("window.shortcut_taken"))),
                }
                .into_any_element()
            })
            .collect::<Vec<_>>()
    }

    /// The first time: who writes the voice, the microphone, the keys, and a try.
    fn welcome_page(&self, cx: &mut Context<Self>) -> Div {
        let Some(island) = self.island.upgrade() else { return div() };
        let (choices, shortcuts, ready) = {
            let island = island.read(cx);
            let voice = island.voice();
            let ready = voice.cloud().map(|c| c.provider.name).or(voice.server_ready().then(|| t!("server.yours")));
            (island.choices(&self.settings), island.shortcuts(), ready)
        };
        let (microphones, mut providers) = self.voice_rows(choices, cx);
        let (mark, said) = match ready {
            Some(name) => (color::ACCENT, t!("welcome.ready", name = name)),
            None => (color::WARNING, t!("welcome.not_ready").to_string()),
        };
        providers.insert(
            0,
            Self::line().child(div().text_size(px(12.5)).text_color(rgb(mark)).child(said)).into_any_element(),
        );
        let keys = shortcuts[0].1.map(|keys| keys.iter().map(|key| i18n::key(key)).collect::<Vec<_>>().join(" + "));
        let try_it = Self::line()
            .child(div().flex_1().min_w_0().child(Self::quiet(t!("welcome.try_says", keys = keys.unwrap_or_default()))))
            .child(Self::button("notepad", t!("welcome.notepad"), false, |_, _, _| {
                if let Err(err) = std::process::Command::new("notepad.exe").spawn() {
                    journal::note(format!("notepad: {err}"));
                }
            }))
            .into_any_element();
        let done = Self::button(
            "welcome-done",
            t!("welcome.done"),
            true,
            cx.listener(|this, _, window, cx| this.show_talk(None, window, cx)),
        );
        div()
            .flex()
            .flex_col()
            .gap(px(26.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .pt(px(8.))
                    .child(div().text_size(px(22.)).line_height(px(28.)).font_weight(FontWeight::SEMIBOLD).child(t!("welcome.title")))
                    .child(Self::quiet(t!("welcome.says"))),
            )
            .child(Self::group(t!("welcome.voice"), providers))
            .child(Self::group(t!("welcome.microphone"), microphones))
            .child(Self::group(t!("welcome.keys"), Self::shortcut_rows(shortcuts)))
            .child(Self::group(t!("welcome.try"), vec![try_it]))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(div().flex_1().child(Self::quiet(t!("welcome.later"))))
                    .child(done),
            )
    }

    fn settings_page(&self, cx: &mut Context<Self>) -> Div {
        let Some(island) = self.island.upgrade() else { return div() };
        let (choices, shortcuts, context) = {
            let island = island.read(cx);
            let config = island.voice().config();
            (island.choices(&self.settings), island.shortcuts(), (config.context_app, config.context_text))
        };
        let (mut microphones, providers) = self.voice_rows(choices, cx);
        let stays = self.island.upgrade().map(|i| {
            let config = i.read(cx).voice().config();
            (!config.keep_mic_open).then_some(config.mic_stays_seconds)
        });
        let stay = |seconds: Option<u64>, name: &str, says: &str| Choice {
            title: name.into(),
            says: says.into(),
            picked: stays == Some(seconds),
            in_use: false,
            dim: false,
            aside: Aside::Nothing,
            action: Action::MicStays(seconds),
        };
        let stay = vec![
            stay(Some(0), t!("stay.no"), t!("stay.no_says")),
            stay(Some(15), t!("stay.short"), t!("stay.short_says")),
            stay(Some(60), t!("stay.long"), t!("stay.long_says")),
            stay(None, t!("stay.always"), t!("stay.always_says")),
        ];
        microphones.push(self.segments(t!("stay.title"), stay, None, cx));

        let asking = island.read(cx).asking();
        let web = asking.web;
        let this = cx.weak_entity();
        let mut questions = self.who_answers(cx);
        if asking.can_search() {
            questions.push(Self::switch("web", t!("web.title"), t!("web.says"), web, move |on, _, cx| {
                let on = *on;
                let _ = this.update(cx, |control, cx| {
                    let _ = control.island.update(cx, |island, cx| {
                        island.set_web(on);
                        cx.notify();
                    });
                    cx.notify();
                });
            }));
        }

        let (app, text) = context;
        // The text never goes without the name: excluded apps are known by it. So while
        // the name stays here, the text is shown off and cannot be changed, and its own
        // choice is kept for when the name goes again.
        let set_app = Self::set_context(!app, text, cx.weak_entity());
        let set_text = Self::set_context(app, !text, cx.weak_entity());
        let text_says = if app { t!("privacy.text_says") } else { t!("privacy.text_needs_app") };
        let mut privacy = vec![
            Self::switch("context-app", t!("privacy.app"), t!("privacy.app_says"), app, set_app),
            Self::switch_if(app, "context-text", t!("privacy.text"), text_says, app && text, set_text),
        ];
        privacy.extend(self.kept_talks(cx));
        let this = cx.weak_entity();
        let updates = island.read(cx).voice().config().updates;
        privacy.push(Self::switch("updates", t!("update.look"), t!("update.look_says"), updates, move |on, _, cx| {
            let on = *on;
            let _ = this.update(cx, |control, cx| {
                let _ = control.island.update(cx, |island, _| island.set_updates(on));
                cx.notify();
            });
        }));

        let shortcuts = Self::shortcut_rows(shortcuts);
        let button =
            self.island.upgrade().map(|i| i.read(cx).voice().config().mouse_button.clone()).unwrap_or_default();
        let mouse = |id: &'static str, name: &str, says: &str| Choice {
            title: name.into(),
            says: says.into(),
            picked: button == id,
            in_use: false,
            dim: false,
            aside: Aside::Nothing,
            action: Action::MouseButton(id),
        };
        let mouse = vec![
            mouse("", t!("mouse.none"), t!("mouse.none_says")),
            mouse("back", t!("mouse.back"), t!("mouse.back_says")),
            mouse("forward", t!("mouse.forward"), t!("mouse.forward_says")),
            mouse("middle", t!("mouse.middle"), t!("mouse.middle_says")),
        ];
        let lives = self.island.upgrade().map(|i| i.read(cx).voice().config().bar.clone()).unwrap_or_default();
        let bar = |id: &'static str, name: &str, says: &str| Choice {
            title: name.into(),
            says: says.into(),
            picked: lives == id,
            in_use: false,
            dim: false,
            aside: Aside::Nothing,
            action: Action::Bar(id),
        };
        let bar = vec![
            bar("top", t!("place.top"), t!("place.top_says")),
            bar("bottom", t!("place.bottom"), t!("place.bottom_says")),
            bar("pill", t!("place.pill"), t!("place.pill_says")),
            bar("floating", t!("place.floating"), t!("place.floating_says")),
            bar("hidden", t!("place.hidden"), t!("place.hidden_says")),
        ];
        let bar = self.segments(t!("place.title"), bar, None, cx);
        let this = cx.weak_entity();
        let sounds = self.island.upgrade().is_some_and(|i| i.read(cx).voice().config().sounds);
        let sound = Self::switch("sounds", t!("sound.title"), t!("sound.says"), sounds, move |on, _, cx| {
            let on = *on;
            let _ = this.update(cx, |control, cx| {
                let _ = control.island.update(cx, |island, _| island.set_sounds(on));
                cx.notify();
            });
        });
        let this = cx.weak_entity();
        let start = self.starts_with_windows;
        let start = Self::switch("startup", t!("startup.title"), t!("startup.says"), start, move |on, _, cx| {
            if let Err(err) = startup::set(*on) {
                journal::note(t!("journal.startup_failed", error = format_args!("{err:#}")));
            }
            let _ = this.update(cx, |control, cx| {
                control.starts_with_windows = startup::is_on();
                cx.notify();
            });
        });
        let sends = self.island.upgrade().map(|i| i.read(cx).voice().config().send.clone()).unwrap_or_default();
        let send = |id: &'static str, name: &str, says: &str| Choice {
            title: name.into(),
            says: says.into(),
            picked: sends == id,
            in_use: false,
            dim: false,
            aside: Aside::Nothing,
            action: Action::Send(id),
        };
        let send = vec![
            send("click", t!("send.click"), t!("send.click_says")),
            send("voice", t!("send.voice"), t!("send.voice_says")),
            send("direct", t!("send.direct"), t!("send.direct_says")),
        ];
        let send = self.segments(t!("send.title"), send, None, cx);
        let mut shortcuts = shortcuts;
        shortcuts.push(self.segments(t!("mouse.title"), mouse, None, cx));

        let this = cx.weak_entity();
        let ordered = island.read(cx).voice().config().takes_orders();
        let mut orders = vec![Self::switch("orders", t!("order.title"), t!("order.says"), ordered, move |on, _, cx| {
            let on = *on;
            let _ = this.update(cx, |control, cx| {
                let _ = control.island.update(cx, |island, cx| {
                    island.set_orders(on, cx);
                    cx.notify();
                });
                cx.notify();
            });
        })];
        let this = cx.weak_entity();
        let sees = island.read(cx).voice().config().control_sees;
        let sees_says = if ordered { t!("order.sees_says") } else { t!("order.sees_needs_orders") };
        let set_sees = move |on: &bool, _: &mut Window, cx: &mut App| {
            let on = *on;
            let _ = this.update(cx, |control, cx| {
                let _ = control.island.update(cx, |island, _| island.set_sees(on));
                cx.notify();
            });
        };
        let title = t!("order.sees");
        orders.push(Self::switch_if(ordered, "orders-see", title, sees_says, ordered && sees, set_sees));
        orders.extend(Self::shortcut_rows(island.read(cx).order_shortcut()));

        let file = |name: &'static str, detail: &'static str, button: AnyElement| {
            Self::line()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().font_weight(FontWeight::MEDIUM).child(name))
                        .child(Self::quiet(detail)),
                )
                .child(button)
                .into_any_element()
        };
        let chosen = self.island.upgrade().map(|i| i.read(cx).voice().config().interface.clone()).unwrap_or_default();
        let language = |id: &'static str, name: &str, says: &str| Choice {
            title: name.into(),
            says: says.into(),
            picked: chosen == id,
            in_use: false,
            dim: false,
            aside: Aside::Nothing,
            action: Action::Language(id),
        };
        let mut languages = vec![language("", t!("menu.automatic"), t!("window.language_auto"))];
        languages.extend(LANGUAGES.iter().map(|l| language(l.id, l.name, t!("window.language_says"))));
        let languages = self.segments(t!("window.language_title"), languages, None, cx);
        let files = vec![
            file(
                t!("files.dictionary"),
                t!("files.dictionary_says"),
                Self::button("open-dictionary", t!("window.open"), false, |_, _, cx| {
                    Self::open_file("dictionary.txt", t!("files.dictionary_start"), cx)
                })
                .into_any_element(),
            ),
            file(
                t!("files.config"),
                t!("files.config_says"),
                Self::button("open-config", t!("window.open"), false, |_, _, cx| {
                    Self::open_file("config.toml", include_str!("../config.example.toml"), cx)
                })
                .into_any_element(),
            ),
        ];

        let page = div().flex().flex_col().gap(px(26.));
        match self.part {
            Part::General => page
                .child(Self::group(t!("place.group"), vec![bar, sound]))
                .child(Self::group(t!("startup.group"), vec![start]))
                .child(Self::group(t!("update.group"), vec![self.version_row(cx)]))
                .child(Self::group(t!("window.language"), vec![languages])),
            Part::Voice => page
                .child(Self::group(t!("bar.transcribing"), providers))
                .child(Self::group(t!("menu.microphone"), microphones)),
            Part::Assistant => page
                .child(Self::group(t!("window.questions"), questions))
                .child(Self::group(t!("key.group"), self.key_rows(cx))),
            Part::Keys => page
                .child(Self::group(t!("window.shortcuts"), shortcuts).child(Self::quiet(t!("window.shortcuts_says"))))
                .child(Self::group(t!("order.group"), orders))
                .child(Self::group(t!("send.group"), vec![send])),
            Part::Privacy => page
                .child(Self::group(t!("window.privacy"), privacy))
                .child(Self::group(t!("window.files"), files)),
        }
    }

    /// The assistant, its model and its effort.
    fn who_answers(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(island) = self.island.upgrade() else { return vec![] };
        let (asking, assistants, models) = {
            let island = island.read(cx);
            (island.asking(), island.assistant_choices(), island.model_choices())
        };
        let mut lines = vec![self.segments(t!("window.who"), assistants, Self::missing(), cx)];
        for (at, (title, choices)) in [t!("window.model"), t!("window.effort")].into_iter().zip(models).enumerate() {
            if at == 0 && choices.len() > FEW {
                lines.push(self.long_list(title, choices, &asking.models, cx));
            } else if !choices.is_empty() {
                lines.push(self.segments(title, choices, None, cx));
            }
        }
        lines
    }

    /// The conversations kept on this PC: whether to, and how to be rid of them.
    fn kept_talks(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(island) = self.island.upgrade() else { return vec![] };
        let keep = island.read(cx).voice().config().keep_conversations;
        let this = cx.weak_entity();
        let mut lines =
            vec![Self::switch("keep-talks", t!("talk.keep"), t!("talk.keep_says"), keep, move |on, _, cx| {
                let on = *on;
                let _ = this.update(cx, |control, cx| {
                    let _ = control.island.update(cx, |island, _| island.keep_conversations(on));
                    cx.notify();
                });
            })];
        let count = history::titles().len();
        if count > 0 {
            let sure = self.erasing_all;
            lines.push(
                Self::line()
                    .child(div().flex_1().child(Self::quiet(t!("talk.count", count = count))))
                    .child(Self::button(
                        "erase-all",
                        if sure { t!("talk.erase_all_sure") } else { t!("talk.erase_all") },
                        sure,
                        cx.listener(move |this, _, _, cx| {
                            if sure && let Err(err) = history::erase_all() {
                                journal::note(t!("journal.talk_not_erased", error = format_args!("{err:#}")));
                            }
                            this.erasing_all = !sure;
                            cx.notify();
                        }),
                    ))
                    .into_any_element(),
            );
        }
        lines
    }

    /// Too many choices to show at once: the current one, and a click unfolds the
    /// others, in parts of two columns.
    fn long_list(
        &self,
        title: &'static str,
        choices: Vec<Choice>,
        models: &[agent::Model],
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.models_open;
        let picked = choices.iter().find(|c| c.picked);
        let (name, says) =
            picked.map_or((t!("window.choose").into(), String::new()), |c| (c.title.clone(), c.says.clone()));
        let button = div()
            .id("long-list")
            .h(px(28.))
            .pl(px(11.))
            .pr(px(8.))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .rounded(px(7.))
            .border_1()
            .border_color(ink(if open { 0.2 } else { EDGE }))
            .bg(ink(0.04))
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .child(name)
            .child(
                svg()
                    .path(if open { "icons/chevron-up.svg" } else { "icons/chevron-down.svg" })
                    .size(px(13.))
                    .text_color(ink(DETAIL)),
            );
        let head = Self::line()
            .id("long-list-line")
            .cursor_pointer()
            .hover(|s| s.bg(ink(HOVER)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().font_weight(FontWeight::MEDIUM).child(title))
                    .when(!says.is_empty(), |s| s.child(Self::quiet(says))),
            )
            .child(button)
            .on_click(cx.listener(|this, _, _, cx| {
                this.models_open = !this.models_open;
                cx.notify();
            }));
        if !open {
            return head.into_any_element();
        }

        let mut parts: Vec<(String, Vec<AnyElement>)> = Vec::new();
        for (at, (choice, model)) in choices.into_iter().zip(models).enumerate() {
            let (here, action) = (choice.picked, choice.action);
            let mark = div().w(px(16.)).flex().flex_none().justify_center();
            let option = div()
                .id(("model", at))
                .w(relative(0.5))
                .h(px(30.))
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(7.))
                .cursor_pointer()
                .text_color(ink(if here { 1. } else { 0.8 }))
                .when(here, |s| s.bg(ink(0.08)).font_weight(FontWeight::MEDIUM))
                .when(!here, |s| s.hover(|s| s.bg(ink(HOVER))))
                .child(if here { mark.child(Island::small_mark(color::ACCENT)) } else { mark })
                .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(choice.title))
                .on_click(cx.listener(move |this, _, window, cx| this.pick(action.clone(), window, cx)))
                .into_any_element();
            match parts.last_mut() {
                Some((group, options)) if *group == model.group => options.push(option),
                _ => parts.push((model.group.clone(), vec![option])),
            }
        }
        let parts = parts.into_iter().map(|(group, options)| {
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .when(!group.is_empty(), |s| s.child(Self::quiet(agent::group_name(&group)).pl(px(32.))))
                .child(div().flex().flex_wrap().children(options))
        });
        let list = div()
            .px(px(6.))
            .pt(px(10.))
            .pb(px(8.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .border_t_1()
            .border_color(ink(HAIRLINE))
            .children(parts);
        div().child(head).child(list).into_any_element()
    }

    /// The assistants that are not offered, and why.
    fn missing() -> Option<String> {
        let found = agent::found();
        let names = |state| {
            let some = ASSISTANTS.iter().zip(&found).filter(|(a, f)| f.state == state && a.needs_installing());
            some.map(|(a, _)| a.name()).collect::<Vec<_>>().join(", ")
        };
        let (absent, out) = (names(State::Absent), names(State::SignedOut));
        let says = [(absent, t!("window.not_installed")), (out, t!("window.not_signed_in"))];
        let says: Vec<_> = says.iter().filter(|(n, _)| !n.is_empty()).map(|(n, why)| format!("{why} : {n}.")).collect();
        (!says.is_empty()).then(|| says.join(" "))
    }

    /// One choice among a few, side by side. The detail is about the current one.
    fn segments(
        &self,
        title: &'static str,
        choices: Vec<Choice>,
        more: Option<String>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let says = choices.iter().find(|c| c.picked).map_or(String::new(), |c| c.says.clone());
        let options = choices.into_iter().enumerate().map(|(at, choice)| {
            let (here, action) = (choice.picked, choice.action);
            div()
                .id(ElementId::Name(format!("{title}-{at}").into()))
                .h(px(24.))
                .px(px(9.))
                .flex()
                .items_center()
                .rounded(px(6.))
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .cursor_pointer()
                .text_color(ink(if here { 1. } else { 0.6 }))
                .when(here, |s| s.bg(ink(0.14)))
                .when(!here, |s| s.hover(|s| s.bg(ink(HOVER))))
                .child(choice.title)
                .on_click(cx.listener(move |this, _, window, cx| this.pick(action.clone(), window, cx)))
        });
        let options = div()
            .flex()
            .flex_wrap()
            .max_w_full()
            .gap(px(2.))
            .p(px(2.))
            .rounded(px(8.))
            .border_1()
            .border_color(ink(EDGE))
            .children(options);
        Self::line()
            .flex_col()
            .items_start()
            .gap(px(8.))
            .child(
                div()
                    .child(div().font_weight(FontWeight::MEDIUM).child(title))
                    .when(!says.is_empty(), |s| s.child(Self::quiet(says))),
            )
            .child(options)
            .children(more.map(Self::quiet))
            .into_any_element()
    }

    /// A click that gives the cleanup more, or less, about the focused app.
    fn set_context(app: bool, text: bool, this: WeakEntity<Self>) -> impl Fn(&bool, &mut Window, &mut App) + 'static {
        move |_, _, cx| {
            let _ = this.update(cx, |control, cx| {
                let _ = control.island.update(cx, |island, _| island.set_context(app, text));
                cx.notify();
            });
        }
    }

    fn switch(
        id: &'static str,
        title: &'static str,
        detail: &'static str,
        on: bool,
        set: impl Fn(&bool, &mut Window, &mut App) + 'static,
    ) -> AnyElement {
        Self::switch_if(true, id, title, detail, on, set)
    }

    /// A switch that can only be used when `usable`; dimmed otherwise.
    fn switch_if(
        usable: bool,
        id: &'static str,
        title: &'static str,
        detail: &'static str,
        on: bool,
        set: impl Fn(&bool, &mut Window, &mut App) + 'static,
    ) -> AnyElement {
        let knob = div().absolute().top(px(2.)).left(px(if on { 18. } else { 2. })).size(px(16.)).rounded_full();
        let track = div()
            .relative()
            .flex_none()
            .w(px(36.))
            .h(px(20.))
            .rounded_full()
            .bg(if on { rgb(color::ACCENT) } else { ink(0.2) })
            .child(knob.bg(gpui_kit::white()));
        let line = Self::line().id(id).child(
            div().flex_1().min_w_0().child(div().font_weight(FontWeight::MEDIUM).child(title)).child(Self::quiet(detail)),
        );
        if !usable {
            return line.child(track.opacity(0.4)).into_any_element();
        }
        line.cursor_pointer()
            .hover(|s| s.bg(ink(HOVER)))
            .child(track)
            .on_click(move |_, window, cx| set(&!on, window, cx))
            .into_any_element()
    }

    /// Where the time went. What was said is left out of the bar: that time is
    /// the user's own.
    fn time_bar(dictation: &Dictation) -> impl IntoElement {
        const FILLS: [u32; 4] = [0xebebeb66, 0x169ad8ff, 0x8fd0f2ff, 0xebebeb2e];
        let steps = dictation.steps();
        let total: Duration = steps.iter().map(|(_, time)| *time).sum();
        let share = |time: Duration| time.as_secs_f32() / total.as_secs_f32().max(0.001);
        let shown = || steps.iter().zip(FILLS).filter(|((_, time), _)| !time.is_zero());
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(div().flex().gap(px(2.)).children(shown().map(|((_, time), fill)| {
                div().h(px(10.)).w(relative(share(*time))).min_w(px(3.)).rounded(px(3.)).bg(rgba(fill))
            })))
            .child(div().flex().flex_wrap().gap_x(px(18.)).gap_y(px(4.)).children(shown().map(
                |((name, time), fill)| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(12.5))
                        .child(div().size(px(8.)).rounded(px(2.)).bg(rgba(fill)))
                        .child(*name)
                        .child(div().text_color(ink(DETAIL)).child(seconds(*time)))
                },
            )))
    }

    fn last_dictation() -> Div {
        let title = t!("diagnostic.last");
        let Some(last) = journal::last() else {
            let hint = t!("diagnostic.empty");
            return Self::group(title, vec![Self::line().child(Self::quiet(hint)).into_any_element()]);
        };
        let (sound, at, by) = (seconds(last.sound), &last.at, &last.by);
        let place = if last.app.is_empty() { String::new() } else { t!("diagnostic.in_app", app = last.app) };
        let summary = if last.question {
            t!("diagnostic.question", sound = sound, at = at, place = place, by = by)
        } else {
            t!("diagnostic.dictation", sound = sound, at = at, place = place, by = by)
        };
        let mut lines = vec![
            div()
                .px(px(14.))
                .py(px(13.))
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(Self::quiet(summary))
                .child(Self::time_bar(&last))
                .into_any_element(),
        ];
        for (name, text) in [(t!("diagnostic.heard"), &last.heard), (t!("diagnostic.written"), &last.written)] {
            if !text.is_empty() {
                lines.push(Self::fact(name, text.clone()).into_any_element());
            }
        }
        if let Some(problem) = last.problem {
            let problem = div().flex_1().min_w_0().text_color(rgb(color::WARNING)).child(problem);
            lines.push(
                Self::line()
                    .child(Self::quiet(t!("diagnostic.problem")).w(px(96.)).flex_none())
                    .child(problem)
                    .into_any_element(),
            );
        }
        Self::group(title, lines)
    }

    fn fact(name: &'static str, value: String) -> Div {
        Self::line()
            .min_h(px(38.))
            .child(Self::quiet(name).w(px(96.)).flex_none())
            .child(div().flex_1().min_w_0().line_height(px(20.)).child(value))
    }

    fn diagnostic_page(&self, cx: &mut Context<Self>) -> Div {
        let state =
            self.state(cx).into_iter().map(|(name, value)| Self::fact(name, value).into_any_element()).collect();

        let mut sound = vec![Self::switch(
            "keep-sound",
            t!("diagnostic.keep"),
            t!("diagnostic.keep_says"),
            journal::keeps_sound(),
            |on, _, _| journal::keep_sound(*on),
        )];
        if journal::sound_file().is_file() {
            sound.push(
                Self::line()
                    .gap(px(8.))
                    .child(div().flex_1().child(Self::quiet(t!("diagnostic.kept"))))
                    .child(Self::button("erase", t!("diagnostic.erase"), false, |_, _, _| {
                        if let Err(err) = std::fs::remove_file(journal::sound_file()) {
                            journal::note(t!("journal.not_erased", error = err));
                        }
                    }))
                    .child(Self::button("listen", t!("diagnostic.listen"), false, |_, _, cx| {
                        cx.open_with_system(&journal::sound_file())
                    }))
                    .into_any_element(),
            );
        }

        // The latest first: no need to scroll to it.
        let mut log: Vec<AnyElement> = journal::lines()
            .into_iter()
            .rev()
            .take(80)
            .map(|(at, text)| {
                div()
                    .px(px(14.))
                    .py(px(7.))
                    .flex()
                    .gap(px(14.))
                    .text_size(px(12.5))
                    .line_height(px(18.))
                    .child(div().flex_none().text_color(ink(DETAIL)).child(at))
                    .child(div().flex_1().min_w_0().child(text))
                    .into_any_element()
            })
            .collect();
        if log.is_empty() {
            log.push(Self::line().child(Self::quiet(t!("diagnostic.log_empty"))).into_any_element());
        }
        let crashed = crash::last().map(|(when, place)| {
            let line = Self::line()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().font_weight(FontWeight::MEDIUM).child(t!("diagnostic.crash")))
                        .child(Self::quiet(t!("diagnostic.crash_says", when = when, place = place))),
                )
                .child(Self::button("open-crash", t!("window.open"), false, |_, _, cx| {
                    cx.open_with_system(&crash::file());
                }));
            Self::group(t!("diagnostic.crashes"), vec![line.into_any_element()])
        });
        let buttons = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(div().flex_1().child(Self::quiet(t!("diagnostic.private"))))
            .child(Self::button(
                "clear",
                t!("diagnostic.clear"),
                false,
                cx.listener(|this, _, _, cx| {
                    journal::clear();
                    this.copied = false;
                    cx.notify();
                }),
            ))
            .child(Self::button(
                "copy",
                if self.copied { t!("diagnostic.copied") } else { t!("diagnostic.copy") },
                true,
                cx.listener(|this, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(this.report(cx)));
                    this.copied = true;
                    cx.notify();
                }),
            ));

        div()
            .flex()
            .flex_col()
            .gap(px(26.))
            .child(Self::last_dictation())
            .child(Self::group(t!("diagnostic.now"), state))
            .child(Self::group(t!("diagnostic.recording"), sound))
            .child(Self::group(t!("diagnostic.log"), log).child(buttons))
            .children(crashed)
    }
}

impl Render for Control {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let full = f32::from(window.viewport_size().width);
        let wide = Self::is_wide(window);
        let out = self.side_out(wide);
        if self.side_moved.is_some_and(|at| at.elapsed() < SLIDE) || self.is_sliding(cx) {
            window.request_animation_frame();
        }
        let sheet = |id: &'static str, page: Div| {
            let page = div().w_full().max_w(px(PAGE_W + 56.)).mx_auto().px(px(28.)).pt(px(6.)).pb(px(36.)).child(page);
            div().id(id).flex_1().min_h_0().overflow_y_scroll().child(page).into_any_element()
        };
        let page = match self.page {
            Page::Talk => self.talk_page(
                if wide { full - SIDE_W * out } else { full },
                f32::from(window.viewport_size().height),
                cx,
            ),
            Page::Brief => sheet("brief-page", self.brief_page(cx)),
            Page::Settings => sheet("settings-page", self.settings_page(cx)),
            Page::Diagnostic => sheet("diagnostic-page", self.diagnostic_page(cx)),
            Page::Welcome => sheet("welcome-page", self.welcome_page(cx)),
        };
        // Small, the side is out of sight: the parts are tabs above the page.
        let page = if self.in_settings() && !wide {
            div().flex_1().min_h_0().flex().flex_col().child(self.tabs(cx)).child(page).into_any_element()
        } else {
            page
        };
        let over = (!wide && out > 0.0).then(|| {
            let close = cx.listener(|this, _: &ClickEvent, window, cx| this.toggle_side(window, cx));
            let side =
                self.side(false, cx).h_auto().absolute().top_0().bottom_0().left(px(SIDE_W * (out - 1.))).occlude();
            deferred(
                div()
                    .id("over")
                    .occlude()
                    .absolute()
                    .top(px(TITLE_H))
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .overflow_hidden()
                    .bg(Rgba { a: 0.5 * out, ..rgb(0x000000) })
                    .on_click(close)
                    .child(side),
            )
        });
        div()
            .size_full()
            .flex()
            .text_color(ink(1.))
            .font_family("Segoe UI Variable Text")
            .text_size(px(13.))
            .line_height(px(19.))
            .relative()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let key = &event.keystroke;
                if key.key == "escape" {
                    this.leave(window, cx);
                } else if key.key == "b" && key.modifiers.control && !key.modifiers.shift {
                    this.toggle_side(window, cx);
                }
            }))
            .bg(win::smoked_glass())
            .children((wide && out > 0.0).then(|| {
                // It slides out whole: its lines do not fold while it moves.
                let side = self.side(true, cx).absolute().top_0().bottom_0().right_0();
                div().relative().flex_none().h_full().w(px(SIDE_W * out)).overflow_hidden().child(side)
            }))
            .child(
                div().flex_1().min_w_0().h_full().flex().flex_col().child(self.title_bar(wide, window, cx)).child(page),
            )
            .children(over)
    }
}
