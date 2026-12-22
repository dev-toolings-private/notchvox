//! The conversations, in the ordinary window: the list on the side, one of them to
//! read, and the place where one types or speaks. A part of `window.rs`.
//!
//! The surfaces are those of the bar's panel: smoked glass, a raised card to write in,
//! chips, and a white button. The thread is laid out like T3 Code's (MIT,
//! github.com/pingdotgg/t3code); the choice of a model and its effort, like Codex's app.

use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::tooltip::Tooltip;

use super::*;
use crate::agent::{Asking, Failure, Model};
use crate::answer;
use crate::history::{self, Asked, Exchange, Title};
use crate::island::{
    CODE_FONT, Ears, ICON_ALERT, ICON_COPY, ICON_FAST, ICON_GLOBE, ICON_PASTE, ICON_SEND, ICON_X, Said,
};

/// The column that is read, and the composer under it.
const COLUMN: f32 = 736.0;
/// The effort of the model, then the list of models in its place.
const PICKER: f32 = 264.0;
const LIST_H: f32 = 480.0;
/// The slider: its length, its height, and the white button that slides.
const TRACK: f32 = 238.0;
const TRACK_H: f32 = 26.0;
const KNOB: f32 = 30.0;
const GLIDE: Duration = Duration::from_millis(420);
/// The water in the slider: how finely its surface is drawn, and how it moves at the
/// lowest effort and at the highest.
const DROP: f32 = 4.0;
const SWELL: (f32, f32) = (1.2, 4.2);
const PACE: (f32, f32) = (1.4, 4.6);
/// A list longer than this can be searched.
const SEARCHED: usize = 14;
/// More lines than this are not drawn: one types a few letters instead.
const MAX_MODELS: usize = 80;
/// Bars of sound while the user speaks.
const WAVE: usize = 120;
/// Over a page, nothing may show through.
const POPUP: u32 = 0x282630;
/// Links shown under an answer.
const MAX_SOURCES: usize = 3;

/// What the page needs besides the conversation itself, which is in `history`.
pub(super) struct Chat {
    /// Its name in `history`.
    talk: String,
    question: Entity<TextareaState>,
    wave: VecDeque<f32>,
    scroll: ScrollHandle,
    /// How it answers is being chosen. In the list of models, whose are shown.
    picking: Option<usize>,
    /// That list, rather than the effort.
    listing: bool,
    /// Has the keyboard meanwhile: the arrows move the slider.
    pick_focus: FocusHandle,
    /// Where the slider leaves from, and when.
    slid: Option<(f32, Instant)>,
    /// The clock of its water.
    opened_at: Instant,
    search: Entity<InputState>,
    /// Words to find in the conversations.
    find: Entity<InputState>,
    /// A click outside just closed that: the same click must not open it again.
    picked_at: Instant,
    /// The conversation whose bin was clicked once.
    erasing: Option<String>,
    /// The answer just copied.
    copied: Option<usize>,
    pub(super) command_copied: bool,
    /// What went wrong with the recording, until the next one.
    problem: Option<String>,
    /// Exchanges at the last look: a new one is shown from its question.
    count: usize,
}

impl Chat {
    pub(super) fn new(talk: Option<String>, window: &mut Window, cx: &mut Context<Control>) -> Self {
        let question = cx.new(|cx| {
            let state = TextareaState::new(window, cx).placeholder(t!("talk.hint"));
            state.auto_grow(1, 8).submit_on_enter(true)
        });
        cx.subscribe_in(&question, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { shift: false, .. } => this.submit_question(window, cx),
            // The button turns from « Parler » into « Envoyer ».
            InputEvent::Change => cx.notify(),
            _ => {}
        })
        .detach();
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t!("picker.search")));
        cx.subscribe_in(&search, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { .. } => {
                if let Some((who, model)) = this.offered(cx).into_iter().next() {
                    this.pick_model(who, model.id, window, cx);
                }
            }
            InputEvent::Change => cx.notify(),
            _ => {}
        })
        .detach();
        let find = cx.new(|cx| InputState::new(window, cx).placeholder(t!("talk.find")));
        cx.subscribe(&find, |_, _, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                cx.notify();
            }
        })
        .detach();
        let talk = talk.unwrap_or_else(history::new_id);
        let scroll = ScrollHandle::new();
        scroll.scroll_to_bottom();
        Self {
            count: history::view(&talk).exchanges.len(),
            talk,
            question,
            wave: VecDeque::from(vec![0.0; WAVE]),
            scroll,
            // `NOTCHVOX_DEMO=talk-picking` opens the choice of a model, to check it.
            picking: std::env::var("NOTCHVOX_DEMO").is_ok_and(|demo| demo == "talk-picking").then_some(0),
            listing: false,
            pick_focus: cx.focus_handle(),
            slid: None,
            opened_at: Instant::now(),
            search,
            find,
            picked_at: Instant::now(),
            erasing: None,
            copied: None,
            command_copied: false,
            problem: None,
        }
    }

    pub(super) fn talk(&self) -> &str {
        &self.talk
    }

    /// Nothing was asked yet.
    pub(super) fn is_new(&self) -> bool {
        history::view(&self.talk).is_empty()
    }

    /// A question is in the field, not sent yet.
    pub(super) fn is_writing(&self, cx: &App) -> bool {
        !self.question.read(cx).value().trim().is_empty()
    }

    pub(super) fn translate(&self, window: &mut Window, cx: &mut Context<Control>) {
        self.question.update(cx, |question, cx| question.set_placeholder(t!("talk.hint"), window, cx));
        self.search.update(cx, |search, cx| search.set_placeholder(t!("picker.search"), window, cx));
        self.find.update(cx, |find, cx| find.set_placeholder(t!("talk.find"), window, cx));
    }
}

impl Control {
    /// Runs 20 times a second, whatever the page. `true` when something moved.
    pub(super) fn follow_talk(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(island) = self.island.upgrade() else { return false };
        match island.update(cx, |island, _| island.take_said()) {
            Some(Said::Question(text, voice, cut)) => {
                self.ask(text, voice, cx);
                self.chat.problem = cut.map(String::from);
            }
            Some(Said::Problem(text)) => self.chat.problem = Some(text),
            None => {}
        }
        if self.page != Page::Talk {
            return false;
        }
        let ears = island.read(cx).ears();
        if let Some(ears) = &ears {
            self.chat.wave.pop_front();
            self.chat.wave.push_back(ears.level);
        }
        let view = history::view(&self.chat.talk);
        if view.exchanges.len() != self.chat.count {
            self.chat.count = view.exchanges.len();
            // Read a long answer from its start.
            self.chat.scroll.scroll_to_top_of_item(self.chat.count.saturating_sub(1));
            self.focus_question(window, cx);
            return true;
        }
        ears.is_some() || view.pending.is_some()
    }

    /// `None` starts a new one.
    pub(super) fn show_talk(&mut self, talk: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.stop_listening(cx);
        self.chat.talk = talk.unwrap_or_else(history::new_id);
        self.chat.count = history::view(&self.chat.talk).exchanges.len();
        (self.chat.erasing, self.chat.copied, self.chat.problem) = (None, None, None);
        (self.chat.picking, self.chat.command_copied, self.list_open) = (None, false, false);
        self.chat.scroll = ScrollHandle::new();
        self.chat.scroll.scroll_to_bottom();
        self.show(Page::Talk, cx);
        self.focus_question(window, cx);
    }

    pub(super) fn focus_question(&self, window: &mut Window, cx: &mut Context<Self>) {
        let handle = self.chat.question.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
    }

    fn submit_question(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let question = self.chat.question.read(cx).value().trim().to_string();
        if question.is_empty() || history::view(&self.chat.talk).pending.is_some() {
            return;
        }
        self.chat.question.update(cx, |input, cx| input.set_value("", window, cx));
        self.ask(question, vec![], cx);
    }

    fn ask(&mut self, question: String, voice: Vec<u8>, cx: &mut Context<Self>) {
        let Some(island) = self.island.upgrade() else { return };
        (self.chat.picking, self.chat.problem, self.chat.command_copied) = (None, None, false);
        let talk = self.chat.talk.clone();
        let Some(number) = history::ask(&talk, &question, voice) else { return };
        let config = island.read(cx).voice().config().clone();
        let answer = cx.background_spawn(async move { history::answer(&talk, number, &config) });
        cx.spawn(async move |this, cx| {
            answer.await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
        self.chat.scroll.scroll_to_bottom();
        cx.notify();
    }

    /// The question comes back, to be corrected.
    fn stop_answer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(asked) = history::give_up(&self.chat.talk) {
            self.chat.question.update(cx, |input, cx| input.set_value(asked.question, window, cx));
            self.focus_question(window, cx);
        }
        cx.notify();
    }

    fn retry(&mut self, cx: &mut Context<Self>) {
        if let Some(asked) = history::take_failed(&self.chat.talk) {
            self.ask(asked.question, asked.voice, cx);
        }
    }

    fn speak(&mut self, cx: &mut Context<Self>) {
        (self.chat.picking, self.chat.problem) = (None, None);
        self.chat.wave = VecDeque::from(vec![0.0; WAVE]);
        let _ = self.island.update(cx, |island, cx| island.listen_for_window(true, cx));
        cx.notify();
    }

    pub(super) fn stop_listening(&mut self, cx: &mut Context<Self>) {
        let _ = self.island.update(cx, |island, cx| island.cancel_for_window(cx));
        cx.notify();
    }

    /// Escape: one step back at a time.
    pub(super) fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let listens = self.island.upgrade().is_some_and(|island| island.read(cx).ears().is_some());
        if listens {
            self.stop_listening(cx);
        } else if self.stop_brief(cx) {
            // The page stays, to choose another folder.
        } else if self.chat.picking.take().is_some() {
            self.focus_question(window, cx);
            cx.notify();
        } else if self.list_open || self.chat.erasing.is_some() {
            (self.list_open, self.chat.erasing) = (false, None);
            cx.notify();
        } else if self.page == Page::Talk && history::view(&self.chat.talk).pending.is_some() {
            self.stop_answer(window, cx);
        } else if !Self::is_wide(window) {
            // A panel leaves with Escape. The conversation is kept.
            window.remove_window();
        }
    }

    /// The first click on the bin asks, the second one erases.
    fn erase(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.chat.erasing.as_ref() != Some(&id) {
            self.chat.erasing = Some(id);
            cx.notify();
            return;
        }
        self.chat.erasing = None;
        match history::erase(&id) {
            Ok(()) if id == self.chat.talk && self.page == Page::Talk => self.show_talk(None, window, cx),
            Ok(()) => {}
            Err(err) => journal::note(t!("journal.talk_not_erased", error = format_args!("{err:#}"))),
        }
        cx.notify();
    }

    // ---------------------------------------------------------------- render

    pub(super) fn find_field(&self) -> impl IntoElement + use<> {
        div()
            .h(px(32.))
            .flex_none()
            .pl(px(10.))
            .flex()
            .items_center()
            .child(svg().path("icons/search.svg").flex_none().size(px(15.)).text_color(ink(DETAIL)))
            .child(div().flex_1().min_w_0().ml(px(-2.)).child(Input::new(&self.chat.find).appearance(false)))
    }

    pub(super) fn talk_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let words = self.chat.find.read(cx).value().trim().to_string();
        let found = (!words.is_empty()).then(|| history::matching(&words));
        let titles = history::titles().into_iter();
        let titles: Vec<Title> =
            titles.filter(|title| found.as_ref().is_none_or(|found| found.contains(&title.id))).collect();
        let today = history::today();
        let mut day = "";
        let mut lines = Vec::new();
        for (at, title) in titles.into_iter().enumerate() {
            let its = match today - title.day {
                ..=0 => t!("talk.today"),
                1 => t!("talk.yesterday"),
                _ => t!("talk.older"),
            };
            if its != day {
                day = its;
                lines.push(Self::quiet(its).flex_none().px(px(10.)).pt(px(16.)).pb(px(5.)).into_any_element());
            }
            lines.push(self.talk_line(at, title, cx));
        }
        if lines.is_empty() && found.is_some() {
            lines.push(Self::quiet(t!("talk.not_found")).px(px(10.)).pt(px(12.)).into_any_element());
        }
        div().id("talks").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().children(lines).into_any_element()
    }

    fn talk_line(&self, at: usize, title: Title, cx: &mut Context<Self>) -> AnyElement {
        let here = self.page == Page::Talk && self.chat.talk == title.id;
        let sure = self.chat.erasing.as_ref() == Some(&title.id);
        let (open, erase) = (title.id.clone(), title.id);
        let bin = div()
            .id(("erase", at))
            .flex_none()
            .h(px(24.))
            .min_w(px(24.))
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .text_size(px(12.))
            .map(|s| {
                if sure {
                    s.flex().px(px(7.)).bg(rgba(0xef444433)).text_color(rgb(0xff9c9c)).child(t!("talk.erase_sure"))
                } else {
                    let icon = svg().path("icons/trash.svg").size(px(13.)).text_color(ink(0.6));
                    s.hidden().group_hover("talk", |s| s.flex()).child(icon)
                }
            })
            .hover(|s| s.bg(if sure { rgba(0xef444455) } else { ink(EDGE) }))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.erase(erase.clone(), window, cx);
            }));
        div()
            .id(("talk", at))
            .group("talk")
            .h(px(32.))
            .flex_none()
            .pl(px(10.))
            .pr(px(4.))
            .flex()
            .items_center()
            .gap(px(4.))
            .rounded(px(8.))
            .cursor_pointer()
            .text_color(ink(if here { 1. } else { 0.72 }))
            .when(here, |s| s.bg(ink(EDGE)))
            .when(!here, |s| s.hover(|s| s.bg(ink(HOVER))))
            .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(title.text))
            .child(bin)
            .on_click(cx.listener(move |this, _, window, cx| this.show_talk(Some(open.clone()), window, cx)))
            .into_any_element()
    }

    /// The question that began the conversation, above it.
    pub(super) fn talk_title(&self) -> String {
        let view = history::view(&self.chat.talk);
        let first = view.exchanges.first().map(|e| e.question.clone());
        let first = first.or(view.pending.map(|asked| asked.question));
        first.map_or(String::new(), |question| question.split_whitespace().collect::<Vec<_>>().join(" "))
    }

    pub(super) fn talk_page(&self, width: f32, height: f32, cx: &mut Context<Self>) -> AnyElement {
        let view = history::view(&self.chat.talk);
        let ears = self.island.upgrade().and_then(|island| island.read(cx).ears());
        let side = if width < 500.0 { 16. } else { 32. };
        // What is left above the composer, for the list of models.
        let room = ((width - 2. * side).min(COLUMN), height - TITLE_H - 150.);
        let composer = self.composer(ears.as_ref(), view.pending.is_some(), view.note, room, cx);
        let column = || div().w_full().max_w(px(COLUMN + 2. * side)).mx_auto().px(px(side));

        // The composer never moves: at the bottom from the first question on.
        let foot = column().flex_none().pb(px(16.)).child(composer);

        if view.is_empty() {
            let keys = self.island.upgrade().and_then(|island| island.read(cx).shortcuts()[1].1);
            let hint = keys.map(|keys| {
                div()
                    .mt(px(8.))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_center()
                    .gap(px(6.))
                    .text_size(px(13.))
                    .text_color(ink(DETAIL))
                    .child(t!("talk.elsewhere"))
                    .child(div().flex().gap(px(4.)).children(keys.iter().map(|key| Island::kbd(key))))
                    .child(t!("talk.and_speak"))
            });
            let start = div()
                .font_family("Segoe UI Variable Display")
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(px(24.))
                .line_height(px(32.))
                .text_center()
                .child(t!("talk.start"));
            let hello = div().flex_1().min_h_0().flex().flex_col().justify_center();
            return div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .child(hello.child(column().child(start).children(hint)))
                .child(foot)
                .into_any_element();
        }

        let last = view.exchanges.len().saturating_sub(1);
        let app = self.island.upgrade().and_then(|island| island.read(cx).writes_in());
        let mut parts: Vec<AnyElement> = Vec::new();
        for (at, exchange) in view.exchanges.iter().enumerate() {
            let app = app.clone().filter(|_| at == last);
            let text = answer::view(&format!("talk-{at}"), &exchange.reply.text, room.0 - 8.);
            let answer = Self::answer().child(text).child(self.foot(at, exchange, app, cx));
            let part = div().child(self.bubble(at, &exchange.question, &exchange.voice, cx)).child(answer);
            parts.push(part.into_any_element());
        }
        let at = parts.len();
        if let Some(asked) = &view.pending {
            let question = self.bubble(at, &asked.question, &asked.voice, cx);
            parts.push(div().child(question).child(self.waiting(asked, cx)).into_any_element());
        }
        if let Some((asked, failure)) = &view.failed {
            let question = self.bubble(at, &asked.question, &asked.voice, cx);
            let retry = cx.listener(|this, _: &ClickEvent, _, cx| this.retry(cx));
            let failed = self.failure(failure, retry, cx);
            parts.push(div().child(question).child(failed).into_any_element());
        }
        let count = parts.len();
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("exchanges")
                    .track_scroll(&self.chat.scroll)
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .pt(px(16.))
                    .pb(px(28.))
                    .children(parts.into_iter().enumerate().map(|(at, part)| {
                        // One child per exchange: the scroll goes from one to another.
                        column().when(at + 1 < count, |s| s.pb(px(28.))).child(part)
                    })),
            )
            .child(foot)
            .into_any_element()
    }

    /// A question. What can be done with it shows under the mouse.
    fn bubble(&self, at: usize, text: &str, voice: &[u8], cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let copied = text.to_string();
        let spoken =
            (!voice.is_empty()).then(|| svg().path("icons/mic.svg").flex_none().size(px(12.)).text_color(ink(DETAIL)));
        let copy = Self::small_button(("copy-question", at), ICON_COPY).on_click(cx.listener(move |_, _, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
        }));
        div()
            .group("question")
            .flex()
            .flex_col()
            .items_end()
            .child(
                div()
                    .max_w(relative(0.8))
                    .px(px(14.))
                    .py(px(9.))
                    .rounded(px(14.))
                    .bg(rgba(color::BUBBLE))
                    .text_size(px(14.))
                    .line_height(px(22.))
                    .child(text.to_string()),
            )
            .child(
                div()
                    .h(px(26.))
                    .pr(px(2.))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .invisible()
                    .group_hover("question", |s| s.visible())
                    .children(spoken)
                    .child(copy),
            )
    }

    /// A square with only an icon.
    fn small_button(id: impl Into<ElementId>, icon: &'static str) -> Stateful<Div> {
        div()
            .id(id)
            .size(px(24.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .cursor_pointer()
            .hover(|s| s.bg(ink(0.08)))
            .child(svg().path(icon).size(px(13.)).text_color(ink(0.55)))
    }

    fn answer() -> Div {
        div()
            .mt(px(6.))
            .px(px(4.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .text_size(px(14.))
            .line_height(px(23.))
            .text_color(ink(0.96))
    }

    /// What to do with an answer, where it comes from, and who gave it.
    fn foot(&self, at: usize, exchange: &Exchange, app: Option<String>, cx: &mut Context<Self>) -> impl IntoElement {
        let item = |name: &'static str, icon: &'static str, tint: Rgba, label: String| {
            div()
                .id((name, at))
                .h(px(24.))
                .px(px(6.))
                .flex()
                .items_center()
                .gap(px(5.))
                .rounded(px(6.))
                .cursor_pointer()
                .hover(|s| s.bg(ink(0.08)).text_color(ink(1.)))
                .child(svg().path(icon).flex_none().size(px(13.)).text_color(tint))
                .child(div().max_w(px(230.)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(label))
        };
        let sources = exchange.reply.sources.iter().take(MAX_SOURCES).enumerate().map(|(n, source)| {
            let url = source.url.clone();
            item(["source-0", "source-1", "source-2"][n], ICON_GLOBE, ink(DETAIL), site(&source.url))
                .on_click(move |_, _, cx| cx.open_url(&url))
        });
        let copied = self.chat.copied == Some(at);
        let (text, written) = (exchange.reply.text.clone(), exchange.reply.text.clone());
        let copy = if copied { "icons/check.svg" } else { ICON_COPY };
        let copy = Self::small_button(("copy-answer", at), copy).on_click(cx.listener(move |this, _, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
            this.chat.copied = Some(at);
            cx.notify();
        }));
        let hand_over = app.map(|name| {
            let label = t!("talk.paste_in", name = name);
            item("hand-over", ICON_PASTE, rgb(color::ACCENT), label).on_click(cx.listener(move |this, _, _, cx| {
                let text = written.clone();
                let _ = this.island.update(cx, |island, cx| island.hand_over(text, cx));
            }))
        });
        div()
            // The icons line up with the text above.
            .ml(px(-6.))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(2.))
            .text_size(px(12.))
            .line_height(px(18.))
            .text_color(ink(0.52))
            .child(copy)
            .children(hand_over)
            .children(sources)
            .child(
                div()
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .children(logo_of_model(&exchange.by).map(|id| logo(id, 12.)))
                    .child(short(&exchange.by).to_string()),
            )
    }

    fn waiting(&self, asked: &Asked, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let turn = Transformation::rotate(radians(self.ticks as f32 * 0.12));
        let circle = svg().path("icons/circle-dashed.svg").flex_none().size(px(14.)).text_color(ink(0.62));
        div()
            .mt(px(8.))
            .px(px(4.))
            .flex()
            .items_center()
            .gap(px(8.))
            .text_color(ink(0.62))
            .child(circle.with_transformation(turn))
            .child(t!("bar.answering"))
            .child(div().text_color(ink(0.4)).child(seconds(asked.since.elapsed())))
            .child(
                div()
                    .id("stop-waiting")
                    .ml(px(4.))
                    .text_color(ink(0.94))
                    .cursor_pointer()
                    .hover(|s| s.underline())
                    .child(t!("test.stop"))
                    .on_click(cx.listener(|this, _, window, cx| this.stop_answer(window, cx))),
            )
    }

    pub(super) fn failure(
        &self,
        failure: &Failure,
        retry: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let copied = self.chat.command_copied;
        let copy = failure.command.map(|command| {
            Self::button(
                "copy-command",
                if copied { t!("answer.copied") } else { t!("answer.copy_command") },
                true,
                cx.listener(move |this, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(command.into()));
                    this.chat.command_copied = true;
                    cx.notify();
                }),
            )
        });
        div()
            .mt(px(14.))
            .p(px(16.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .rounded(px(12.))
            .bg(ink(GROUP))
            .border_1()
            .border_color(ink(EDGE))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(svg().path(ICON_ALERT).flex_none().size(px(15.)).text_color(rgb(color::WARNING)))
                    .child(failure.title),
            )
            .child(div().text_color(ink(0.7)).child(Island::rich(&failure.text, 0xa8a8ad)))
            .children(failure.command.map(|command| {
                div()
                    .px(px(11.))
                    .py(px(8.))
                    .rounded(px(8.))
                    .bg(rgba(color::WELL))
                    .font_family(CODE_FONT)
                    .text_size(px(12.))
                    .child(command)
            }))
            .child(div().flex().gap(px(8.)).children(copy).child(Self::button(
                "retry",
                t!("answer.retry"),
                failure.command.is_none(),
                retry,
            )))
            .into_any_element()
    }

    /// The box under the conversation: the field, or the voice. One line of controls
    /// under both, so that it keeps its height.
    fn composer(
        &self,
        ears: Option<&Ears>,
        waits: bool,
        note: Option<&'static str>,
        room: (f32, f32),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let inside = match ears {
            Some(ears) => self.listening(ears, cx).into_any_element(),
            None => self.typing(waits, room.0 < 400., cx).into_any_element(),
        };
        let problem = self.chat.problem.clone().or(note.map(String::from)).filter(|_| ears.is_none());
        div()
            .relative()
            .w_full()
            .children(problem.map(|problem| {
                let problem = Self::quiet(problem).text_color(rgb(color::WARNING));
                div().px(px(4.)).pb(px(8.)).child(problem)
            }))
            .children(self.chat.picking.map(|tab| self.picker(tab, room, cx)))
            .child(
                div()
                    .min_h(px(106.))
                    .flex()
                    .flex_col()
                    .rounded(px(16.))
                    .bg(rgba(color::RAISED))
                    .border_1()
                    .border_color(rgba(color::BORDER))
                    .child(inside),
            )
            .into_any_element()
    }

    /// Round and white, at the end of the line: send, stop or speak.
    fn round(inside: impl IntoElement) -> Stateful<Div> {
        div()
            .id("main")
            .size(px(32.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .cursor_pointer()
            .bg(rgb(color::FOREGROUND))
            .hover(|s| s.bg(rgb(0xffffff)))
            .child(inside)
    }

    fn square() -> Div {
        div().size(px(10.)).rounded(px(2.5)).bg(rgb(color::BACKGROUND))
    }

    /// A chip of the line.
    fn control(id: &'static str) -> Stateful<Div> {
        div()
            .id(id)
            .h(px(28.))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(6.))
            .rounded_full()
            .border_1()
            .border_color(rgba(color::BORDER))
            .text_size(px(12.5))
            .text_color(ink(0.92))
            .cursor_pointer()
            .hover(|s| s.bg(rgba(color::SECONDARY)))
    }

    fn typing(&self, waits: bool, narrow: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let asking = self.island.upgrade().map(|island| island.read(cx).asking());
        let typed = !self.chat.question.read(cx).value().trim().is_empty();
        let model = asking.as_ref().map(|asking| {
            let name = asking.name();
            let name = if name.is_empty() { t!("assistant.who").to_string() } else { short(&name).to_string() };
            let effort = asking.effort_name();
            Self::control("model")
                .min_w_0()
                .when(self.chat.picking.is_some(), |s| s.bg(rgba(color::SECONDARY)))
                .children((!asking.speed.is_empty()).then(|| Self::zap(13.)))
                .children(asking.who.map(|at| logo(ASSISTANTS[at].id, 15.)))
                .children(asking.who.filter(|at| ASSISTANTS[*at].by_key()).map(|_| {
                    // Billed per question: not the account of the same maker.
                    svg().path("icons/key-round.svg").flex_none().size(px(11.)).text_color(ink(DETAIL))
                }))
                .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(name))
                .when(!effort.is_empty(), |s| s.child(div().flex_none().text_color(ink(DETAIL)).child(effort)))
                .on_click(cx.listener(|this, _, window, cx| this.open_picker(window, cx)))
        });
        let web = asking.as_ref().filter(|asking| asking.can_search()).map(|asking| {
            let on = asking.web;
            let tint = if on { rgb(color::ACCENT) } else { ink(0.6) };
            Self::control("web-chip")
                .flex_none()
                .text_color(ink(if on { 0.92 } else { 0.6 }))
                .when(!on, |s| s.border_color(rgba(0)))
                .child(svg().path(ICON_GLOBE).size(px(15.)).text_color(tint))
                .when(!narrow, |s| s.child("Web"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let _ = this.island.update(cx, |island, _| island.set_web(!on));
                    cx.notify();
                }))
        });
        let dark = |icon: &'static str| svg().path(icon).size(px(16.)).text_color(rgb(color::BACKGROUND));
        let main = match (waits, typed) {
            (true, _) => {
                Self::round(Self::square()).on_click(cx.listener(|this, _, window, cx| this.stop_answer(window, cx)))
            }
            (_, true) => Self::round(dark(ICON_SEND))
                .on_click(cx.listener(|this, _, window, cx| this.submit_question(window, cx))),
            _ => Self::round(dark("icons/mic.svg")).on_click(cx.listener(|this, _, _, cx| this.speak(cx))),
        };
        let field = Textarea::new(&self.chat.question).appearance(false).text_size(px(14.));
        div()
            .flex_1()
            .flex()
            .flex_col()
            .justify_between()
            .child(div().px(px(4.)).pt(px(6.)).text_size(px(14.)).child(field))
            .child(
                div()
                    .pl(px(8.))
                    .pr(px(9.))
                    .pb(px(9.))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .children(web)
                    .child(div().flex_1())
                    .children(model)
                    .child(div().flex_none().pl(px(4.)).child(main)),
            )
    }

    fn listening(&self, ears: &Ears, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let alone = self.island.upgrade().is_some_and(|island| island.read(cx).ends_alone());
        let says = match &ears.transcribing {
            Some(by) => by.map_or(t!("bar.transcribing").to_string(), |name| t!("bar.transcribing_by", name = name)),
            None if !ears.live => t!("bar.starting").into(),
            None if !ears.heard.is_empty() => ears.heard.clone(),
            None if alone => t!("talk.on_silence").into(),
            None => t!("bar.listening").into(),
        };
        let sound = div().h(px(52.)).mx(px(16.)).mt(px(6.)).flex().items_center().overflow_hidden();
        // No bars before the sound, nor after: they would say "speak now".
        let sound =
            if ears.live && ears.transcribing.is_none() {
                sound.justify_end().gap(px(3.)).children(self.chat.wave.iter().map(|level| {
                    div().w(px(3.)).flex_none().h(px(3. + level * 42.)).rounded_full().bg(rgb(color::ACCENT))
                }))
            } else {
                sound.child(Island::moving_mark(self.ticks as f32 * 0.36))
            };
        let stop = ears.transcribing.is_none().then(|| {
            Self::round(Self::square()).on_click(cx.listener(|this, _, _, cx| {
                let _ = this.island.update(cx, |island, cx| island.stop_for_window(cx));
                cx.notify();
            }))
        });
        let cancel = Self::control("cancel")
            .flex_none()
            .child(svg().path(ICON_X).size(px(15.)).text_color(ink(0.7)))
            .on_click(cx.listener(|this, _, _, cx| this.stop_listening(cx)));
        let says = div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(says);
        div().flex_1().flex().flex_col().justify_between().child(sound).child(
            div()
                .h(px(41.))
                .pl(px(8.))
                .pr(px(9.))
                .pb(px(9.))
                .flex()
                .items_center()
                .gap(px(6.))
                .text_color(ink(0.55))
                .child(cancel)
                .child(says)
                .children(stop),
        )
    }

    // ---------------------------------------------------------------- who answers

    fn open_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.chat.picking.is_some() || self.chat.picked_at.elapsed() < Duration::from_millis(250) {
            self.chat.picking = None;
            cx.notify();
            return;
        }
        let Some(island) = self.island.upgrade() else { return };
        let asking = island.read(cx).asking();
        self.chat.problem = None;
        self.chat.picking = asking.who.or_else(|| Self::assistants_there(None).into_iter().next()).or(Some(0));
        self.chat.slid = None;
        if asking.efforts().len() > 1 || !asking.speeds().is_empty() {
            self.chat.listing = false;
            window.focus(&self.chat.pick_focus.clone(), cx);
        } else {
            self.open_list(window, cx);
        }
        island.update(cx, |island, cx| island.look_for_assistants(cx));
        cx.notify();
    }

    fn open_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.chat.listing = true;
        self.chat.search.update(cx, |search, cx| search.set_value("", window, cx));
        let handle =
            if self.searches() { self.chat.search.read(cx).focus_handle(cx) } else { self.chat.pick_focus.clone() };
        window.focus(&handle, cx);
        cx.notify();
    }

    /// Is the list in sight too long to be read at a glance?
    fn searches(&self) -> bool {
        self.chat.picking.is_some_and(|tab| agent::found().get(tab).is_some_and(|f| f.models.len() > SEARCHED))
    }

    /// Those that are installed or have a key, and the chosen one in any case.
    fn assistants_there(chosen: Option<usize>) -> Vec<usize> {
        let found = agent::found();
        let there = |at: &usize| found.get(*at).is_some_and(|f| f.state != State::Absent);
        (0..ASSISTANTS.len()).filter(|at| chosen == Some(*at) || there(at)).collect()
    }

    /// The models to show, and whose they are: the assistant's in sight, or all of them
    /// once something is typed.
    fn offered(&self, cx: &App) -> Vec<(usize, Model)> {
        let Some(tab) = self.chat.picking else { return vec![] };
        let found = agent::found();
        let ready = |at: &usize| found.get(*at).is_some_and(|f| f.state == State::Ready);
        let models = |at: usize| found.get(at).map(|f| f.models.clone()).unwrap_or_default();
        let typed = self.chat.search.read(cx).value().trim().to_lowercase();
        if typed.is_empty() {
            let models = if ready(&tab) { models(tab) } else { vec![] };
            return models.into_iter().map(|model| (tab, model)).collect();
        }
        let mut all = Vec::new();
        for at in (0..ASSISTANTS.len()).filter(ready) {
            for model in models(at) {
                let words = format!("{} {} {}", ASSISTANTS[at].name(), model.name, agent::group_name(&model.group));
                if typed.split_whitespace().all(|word| words.to_lowercase().contains(word)) {
                    all.push((at, model));
                }
            }
        }
        all
    }

    fn pick_model(&mut self, who: usize, model: String, window: &mut Window, cx: &mut Context<Self>) {
        let _ = self.island.update(cx, |island, cx| {
            island.apply(Action::Assistant(Some(who)));
            island.apply(Action::Model(model));
            cx.notify();
        });
        // Then its own effort, when it has a choice.
        let more = self.island.upgrade().is_some_and(|island| {
            let asking = island.read(cx).asking();
            asking.efforts().len() > 1 || !asking.speeds().is_empty()
        });
        self.chat.picking = more.then_some(who);
        (self.chat.listing, self.chat.slid) = (false, None);
        if more {
            window.focus(&self.chat.pick_focus.clone(), cx);
        } else {
            self.focus_question(window, cx);
        }
        cx.notify();
    }

    fn picker(&self, tab: usize, room: (f32, f32), cx: &mut Context<Self>) -> AnyElement {
        let Some(asking) = self.island.upgrade().map(|island| island.read(cx).asking()) else {
            return div().into_any_element();
        };
        let inside = if self.chat.listing {
            self.model_list(tab, &asking, LIST_H.min(room.1 + 70.), cx).into_any_element()
        } else {
            self.effort_card(&asking, cx).into_any_element()
        };
        deferred(
            div()
                .id("picker")
                .track_focus(&self.chat.pick_focus)
                .occlude()
                .absolute()
                // Above the name it changes.
                .right(px(48.))
                .bottom(px(44.))
                .w(px(PICKER.min(room.0)))
                .overflow_hidden()
                .rounded(px(18.))
                .bg(rgb(POPUP))
                .border_1()
                .border_color(ink(0.12))
                .shadow_lg()
                .child(inside)
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                    let step = match event.keystroke.key.as_str() {
                        _ if this.chat.listing => return,
                        "left" | "down" => -1,
                        "right" | "up" => 1,
                        _ => return,
                    };
                    this.step_effort(step, cx);
                    cx.stop_propagation();
                }))
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    (this.chat.picking, this.chat.picked_at) = (None, Instant::now());
                    cx.notify();
                })),
        )
        .into_any_element()
    }

    /// The effort and its slider, under the name of the model, which opens the list.
    fn effort_card(&self, asking: &Asking, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let efforts = asking.efforts();
        let name = short(&asking.name()).to_string();
        let model = div()
            .id("which-model")
            .max_w(px(180.))
            .h(px(22.))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(3.))
            .rounded(px(7.))
            .cursor_pointer()
            .text_size(px(13.))
            .text_color(ink(0.62))
            .hover(|s| s.bg(ink(0.08)).text_color(ink(0.9)))
            .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(name))
            .child(svg().path("icons/chevron-right.svg").flex_none().size(px(13.)).text_color(ink(DETAIL)))
            .on_click(cx.listener(|this, _, window, cx| this.open_list(window, cx)));
        let title = div()
            .text_size(px(14.))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(color::ACCENT))
            .child(asking.effort_name());
        div()
            .relative()
            .w_full()
            .p(px(12.))
            .flex()
            .flex_col()
            .items_center()
            .children(self.speed_button(asking, cx))
            .when(!asking.effort.is_empty(), |s| s.child(title))
            .child(model)
            .when(efforts.len() > 1, |s| s.child(self.slider(asking, &efforts, cx).mt(px(10.))))
    }

    /// Faster costs more: it is said before the click, not after.
    fn speed_button(&self, asking: &Asking, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let (who, speeds) = (asking.who?, asking.speeds());
        let next = match speeds.iter().position(|speed| *speed == asking.speed) {
            Some(at) => speeds.get(at + 1).copied().unwrap_or_default(),
            None => speeds.first().copied()?,
        };
        let says = match next {
            "" => t!("speed.back").to_string(),
            next => format!("{}. {}", agent::speed_name(next), ASSISTANTS[who].speed_says()),
        };
        let on = !asking.speed.is_empty();
        let tint = if on { rgb(color::ACCENT) } else { ink(0.45) };
        // Two speeds above the usual one have the same mark: the rarer one has its name.
        let name = (asking.speed == "ultrafast").then(|| agent::speed_name("ultrafast"));
        Some(
            div()
                .id("speed")
                .absolute()
                .left(px(9.))
                .top(px(9.))
                .h(px(28.))
                .min_w(px(28.))
                .px(px(6.))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(4.))
                .rounded(px(8.))
                .cursor_pointer()
                .text_size(px(11.))
                .text_color(rgb(color::ACCENT))
                .hover(|s| s.bg(ink(0.08)))
                .child(svg().path(ICON_FAST).flex_none().size(px(15.)).text_color(tint))
                .children(name)
                .tooltip(move |window, cx| Tooltip::new(says.clone()).build(window, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let _ = this.island.update(cx, |island, cx| {
                        island.apply(Action::Speed(next));
                        cx.notify();
                    });
                    cx.notify();
                })),
        )
    }

    /// Where the button of the slider is, counted in efforts.
    fn slid_to(&self, at: usize) -> f32 {
        let Some((from, since)) = self.chat.slid else { return at as f32 };
        let time = (since.elapsed().as_secs_f32() / GLIDE.as_secs_f32()).min(1.0);
        // A swell: it goes a little past its place, then settles back.
        let gone = (-6.5 * time).exp() * (time * 9.0).cos();
        at as f32 + (from - at as f32) * if time >= 1.0 { 0.0 } else { gone }
    }

    /// The effort is in sight, and its water moves.
    pub(super) fn is_sliding(&self, cx: &App) -> bool {
        let card = self.chat.picking.is_some() && !self.chat.listing;
        card && (!cx.reduce_motion() || self.chat.slid.is_some_and(|(_, since)| since.elapsed() < GLIDE))
    }

    fn set_effort(&mut self, effort: &'static str, cx: &mut Context<Self>) {
        let Some(island) = self.island.upgrade() else { return };
        let asking = island.read(cx).asking();
        let Some(at) = asking.efforts().iter().position(|e| e.id == asking.effort) else { return };
        if asking.effort == effort {
            return;
        }
        self.chat.slid = (!cx.reduce_motion()).then(|| (self.slid_to(at), Instant::now()));
        island.update(cx, |island, cx| {
            island.apply(Action::Effort(effort));
            cx.notify();
        });
        cx.notify();
    }

    fn step_effort(&mut self, step: isize, cx: &mut Context<Self>) {
        let Some(asking) = self.island.upgrade().map(|island| island.read(cx).asking()) else { return };
        let efforts = asking.efforts();
        let Some(at) = efforts.iter().position(|e| e.id == asking.effort) else { return };
        if let Some(next) = at.checked_add_signed(step).and_then(|at| efforts.get(at)) {
            self.set_effort(next.id, cx);
        }
    }

    fn slider(&self, asking: &Asking, efforts: &[&'static agent::Effort], cx: &mut Context<Self>) -> Div {
        /// Dust in the light, as it thinks: where, and how bright.
        const DUST: [(f32, f32, f32); 9] = [
            (0.07, 0.30, 0.5),
            (0.16, 0.68, 0.3),
            (0.27, 0.22, 0.4),
            (0.36, 0.55, 0.6),
            (0.48, 0.78, 0.35),
            (0.57, 0.32, 0.5),
            (0.69, 0.60, 0.4),
            (0.80, 0.20, 0.6),
            (0.91, 0.72, 0.3),
        ];
        let at = efforts.iter().position(|e| e.id == asking.effort).unwrap_or_default();
        let now = self.slid_to(at);
        let spot = |at: f32| KNOB / 2. + at * (TRACK - KNOB) / (efforts.len() - 1) as f32;
        let dot = |x: f32, y: f32, size: f32, tint: Rgba| {
            div().absolute().left(px(x - size / 2.)).top(px(y - size / 2.)).size(px(size)).rounded_full().bg(tint)
        };
        let ahead = (0..efforts.len()).filter(|at| *at as f32 > now + 0.5);
        let ahead = ahead.map(|at| dot(spot(at as f32), TRACK_H / 2., 4., ink(0.35)));
        let reached = spot(now);
        // The more it thinks, the higher and faster the water.
        let energy = now / (efforts.len() - 1) as f32;
        let calm = cx.reduce_motion();
        let time = if calm { 0.0 } else { self.chat.opened_at.elapsed().as_secs_f32() };
        let (swell, pace) = (SWELL.0 + (SWELL.1 - SWELL.0) * energy, PACE.0 + (PACE.1 - PACE.0) * energy);
        let filled = reached + KNOB / 2.;
        let surface = move |x: f32, shift: f32| {
            let waves = (x * 0.085 - time * pace + shift).sin() + 0.5 * (x * 0.19 + time * pace * 0.7 + shift).sin();
            TRACK_H * 0.52 + swell * waves
        };
        // Two waves, one behind the other, cut to the round ends of the groove.
        let water = canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let radius = TRACK_H / 2.;
                let ends = |x: f32| {
                    let off = (radius - x).max(x - (filled - radius)).max(0.);
                    let half = (radius * radius - off * off).max(0.).sqrt();
                    (radius - half, radius + half)
                };
                let at = |x: f32, y: f32| bounds.origin + point(px(x), px(y));
                let mut wave = |shift: f32, lift: f32, tint: Rgba| {
                    let mut path = PathBuilder::fill();
                    let steps = (filled / DROP).ceil() as usize;
                    let xs = (0..=steps).map(|step| (step as f32 * DROP).min(filled));
                    for (step, x) in xs.clone().enumerate() {
                        let (top, bottom) = ends(x);
                        let y = (surface(x, shift) - lift).clamp(top, bottom);
                        if step == 0 { path.move_to(at(x, y)) } else { path.line_to(at(x, y)) }
                    }
                    for x in xs.rev() {
                        path.line_to(at(x, ends(x).1));
                    }
                    path.close();
                    if let Ok(path) = path.build() {
                        window.paint_path(path, tint);
                    }
                };
                wave(2.1, 2.0, rgb(0x2aa9e4));
                wave(0.0, 0.0, rgb(0x1188c4));
            },
        )
        .absolute()
        .inset_0();
        // Dust rises with the water, drifting along.
        let dust = DUST.iter().map(|(x, y, light)| {
            let x = (x * TRACK + time * pace * 6.0) % TRACK;
            let y = y * TRACK_H + (time * pace * 0.9 + x * 0.05).sin() * swell * 0.6;
            (x, y, *light)
        });
        let dust = dust.filter(|(x, _, _)| *x < reached - KNOB / 2. - 2.);
        let dust = dust.map(|(x, y, light)| dot(x, y, 2., ink(light * (0.6 + 0.4 * energy))));
        let water = div()
            .absolute()
            .top_0()
            .left_0()
            .h_full()
            .w(px(filled))
            .rounded_full()
            .overflow_hidden()
            .bg(rgb(0x4cc0f2))
            .child(water)
            .children(dust);
        let groove = div()
            .absolute()
            .left_0()
            .top(px((KNOB - TRACK_H) / 2.))
            .w_full()
            .h(px(TRACK_H))
            .rounded_full()
            .overflow_hidden()
            .bg(ink(0.09))
            .child(water)
            .children(ahead);
        let knob = dot(reached, KNOB / 2., KNOB, rgb(0xffffff)).shadow_md();
        // Each effort has its part of the groove: a click goes there, and so does a drag.
        let parts = efforts.iter().enumerate().map(|(at, effort)| {
            let effort = effort.id;
            let half = (spot(1.) - spot(0.)) / 2.;
            let left = if at == 0 { 0. } else { spot(at as f32) - half };
            let right = if at + 1 == efforts.len() { TRACK } else { spot(at as f32) + half };
            div()
                .id(effort)
                .absolute()
                .top_0()
                .left(px(left))
                .w(px(right - left))
                .h_full()
                .cursor_pointer()
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| this.set_effort(effort, cx)))
                .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                    if event.dragging() {
                        this.set_effort(effort, cx);
                    }
                }))
        });
        div().relative().w(px(TRACK)).h(px(KNOB)).child(groove).child(knob).children(parts)
    }

    fn model_list(&self, tab: usize, asking: &Asking, height: f32, cx: &mut Context<Self>) -> Div {
        let searches = self.searches();
        let searching = searches && !self.chat.search.read(cx).value().trim().is_empty();
        let lines = self.model_lines(asking, cx);
        let ready = agent::found().get(tab).is_some_and(|f| f.state == State::Ready);
        let says = match ready {
            _ if searching && lines.is_empty() => t!("picker.nothing").to_string(),
            true => ASSISTANTS[tab].says(),
            false => t!("assistant.unavailable", name = ASSISTANTS[tab].name()),
        };
        let there = Self::assistants_there(asking.who);
        let marks = (there.len() > 1).then(|| {
            let marks = there.into_iter().map(|at| self.mark_of(at, tab == at, cx));
            // Last: the list grows upwards, and they stay under the mouse.
            let row = div().flex_none().px(px(8.)).py(px(6.)).flex().flex_wrap().gap(px(2.)).children(marks);
            row.border_t_1().border_color(ink(0.08))
        });
        let search = searches.then(|| {
            div()
                .h(px(34.))
                .flex_none()
                .mx(px(8.))
                .mb(px(4.))
                .px(px(8.))
                .flex()
                .items_center()
                .rounded(px(9.))
                .bg(ink(0.05))
                .child(svg().path("icons/search.svg").flex_none().size(px(13.)).text_color(ink(0.45)))
                .child(div().flex_1().min_w_0().child(Input::new(&self.chat.search).appearance(false)))
        });
        let says = Self::quiet(says).text_size(px(11.5)).line_height(px(16.));
        div()
            .max_h(px(height))
            .w_full()
            .flex()
            .flex_col()
            .child(Self::quiet(t!("picker.title")).flex_none().px(px(14.)).pt(px(11.)).pb(px(8.)))
            .children(search)
            .child(
                div()
                    .id("offered")
                    .flex_initial()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(6.))
                    .flex()
                    .flex_col()
                    .children(lines),
            )
            .child(div().flex_none().px(px(14.)).pt(px(7.)).pb(px(9.)).child(says))
            .children(marks)
    }

    fn mark_of(&self, at: usize, here: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let ready = agent::found().get(at).is_some_and(|f| f.state == State::Ready);
        div()
            .id(("who", at))
            .size(px(30.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            .cursor_pointer()
            .when(!ready, |s| s.opacity(0.4))
            .when(here, |s| s.bg(ink(0.12)))
            .when(!here, |s| s.hover(|s| s.bg(ink(0.07))))
            .relative()
            .child(logo(ASSISTANTS[at].id, 17.))
            // The same maker may answer with an account or with a key.
            .children(ASSISTANTS[at].by_key().then(|| {
                let key = svg().path("icons/key-round.svg").size(px(8.)).text_color(ink(0.9));
                let badge = div().absolute().right(px(1.)).bottom(px(1.)).size(px(12.)).rounded_full();
                badge.bg(rgb(0x3a3a40)).flex().items_center().justify_center().child(key)
            }))
            .tooltip(move |window, cx| Tooltip::new(ASSISTANTS[at].name()).build(window, cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.chat.picking = Some(at);
                this.open_list(window, cx);
            }))
    }

    fn model_lines(&self, asking: &Asking, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let line = |(at, (who, model)): (usize, (usize, Model))| {
            let here = model.id == asking.model && asking.who == Some(who);
            let group = agent::group_name(&model.group);
            let name = short(&model.name).to_string();
            div()
                .id(("offered", at))
                .h(px(30.))
                .flex_none()
                .px(px(8.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(8.))
                .text_size(px(13.))
                .cursor_pointer()
                .hover(|s| s.bg(ink(0.09)))
                .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(name))
                .child(div().flex_1())
                .when(!group.is_empty(), |s| {
                    s.child(div().flex_none().text_size(px(11.5)).text_color(ink(0.4)).child(group))
                })
                .children(here.then(|| svg().path("icons/check.svg").flex_none().size(px(14.)).text_color(ink(0.8))))
                .on_click(cx.listener(move |this, _, window, cx| this.pick_model(who, model.id.clone(), window, cx)))
                .into_any_element()
        };
        self.offered(cx).into_iter().take(MAX_MODELS).enumerate().map(line).collect()
    }

    fn zap(size: f32) -> Svg {
        svg().path(ICON_FAST).flex_none().size(px(size)).text_color(rgb(color::ACCENT))
    }
}

/// The mark of an assistant, by its id: its maker's, shown only to say who answers. One
/// that has none here gets its initials in a small tile.
fn logo(id: &str, size: f32) -> Div {
    let tile = div().flex_none().h(px(size)).min_w(px(size)).flex().items_center().justify_center();
    if let Some((path, tint)) = picture(id) {
        return tile.child(svg().path(path).size(px(size)).text_color(tint));
    }
    tile.px(px(size * 0.14))
        .rounded(px(size * 0.28))
        .bg(ink(0.12))
        .text_size(px(size * 0.56))
        .line_height(px(size))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(ink(0.92))
        .child(initials(id))
}

fn picture(id: &str) -> Option<(&'static str, Rgba)> {
    Some(match id {
        "claude" => ("logos/claude.svg", rgb(0xd97757)),
        "codex" | "openai" => ("logos/openai.svg", ink(0.95)),
        "grok" => ("logos/grok.svg", ink(0.95)),
        "opencode" => ("logos/opencode.svg", ink(0.95)),
        "serveur" => ("icons/server.svg", ink(0.8)),
        _ => return None,
    })
}

fn initials(id: &str) -> &'static str {
    match id {
        "mistral" => "M",
        "groq" => "Gq",
        _ => "?",
    }
}

/// An answer only remembers the name of its model.
fn logo_of_model(name: &str) -> Option<&'static str> {
    let makers = [("Claude", "claude"), ("GPT", "openai"), ("Grok", "grok")];
    makers.into_iter().find_map(|(start, id)| name.starts_with(start).then_some(id))
}

/// Next to its mark, « Claude Opus 5.5 » is « Opus 5.5 ».
fn short(name: &str) -> &str {
    name.strip_prefix("Claude ").unwrap_or(name)
}

/// « git-scm.com » for a page of that site.
fn site(url: &str) -> String {
    let after = url.split_once("://").map_or(url, |(_, rest)| rest);
    let host = after.split(['/', '?', '#']).next().unwrap_or(after);
    host.strip_prefix("www.").unwrap_or(host).to_string()
}

/// Sample conversations for `NOTCHVOX_DEMO=talk…`, and the one to show.
pub fn demo_talks(demo: &str) -> Option<String> {
    use crate::agent::{Conversation, Reply, Source};

    let voices: [&[f32]; 2] = [
        &[0.7, 0.8, 0.45, 0.5, 0.2, 0.1, 0.3, 0.4, 0.5, 1.0, 0.6, 0.85, 0.5, 0.2, 0.25],
        &[1.0, 0.6, 0.8, 0.5, 0.2, 0.15, 0.1, 0.3, 0.75, 0.6],
    ];
    let exchange = |question: &str, answer: &str, by: &str, voice: &[f32], source: bool| Exchange {
        question: question.into(),
        reply: Reply {
            text: answer.into(),
            sources: source
                .then(|| Source { title: "Git".into(), url: "https://git-scm.com/docs/git-branch".into() })
                .into_iter()
                .collect(),
        },
        by: by.into(),
        voice: voice.iter().map(|level| (level * 100.) as u8).collect(),
    };
    let git = [
        exchange(
            "Comment renommer une branche Git que j'ai déjà poussée ?",
            "Renomme-la d'abord sur ton PC avec `git branch -m nouveau-nom`, puis envoie-la avec \
             `git push -u origin nouveau-nom`.\n\nSupprime ensuite l'ancienne sur le serveur avec \
             `git push origin --delete ancien-nom`.",
            "Claude Opus 5.5",
            voices[0],
            true,
        ),
        exchange(
            "Et si quelqu'un travaille déjà dessus ?",
            "Préviens cette personne avant de supprimer l'ancienne. Elle récupère la nouvelle avec `git fetch`, \
             puis s'y place avec `git switch nouveau-nom`.",
            "GPT-6.2 Sol",
            voices[1],
            false,
        ),
        exchange(
            "Comment vérifier que l'ancienne a bien disparu ?",
            "Lance `git fetch --prune`, puis `git branch -r` : elle ne doit plus être dans la liste.",
            "Claude Opus 5.5",
            &[],
            false,
        ),
    ];
    let others = [
        ("Quel micro USB pour dicter ?", 9),
        ("Explique-moi un tunnel SSH", 6),
        ("Comment préparer un entretien technique ?", 3),
        ("Résume cet e-mail en trois points", 1),
        ("Pourquoi mes AirPods coupent le son ?", 1),
        ("Une idée de repas sans cuisson ?", 0),
        ("C'est quoi la différence entre GPTQ et AWQ ?", 0),
    ];
    let keep = |id: &str, exchange: &Exchange| history::add(id, exchange, Conversation::default(), false);
    for (at, (question, days_ago)) in others.into_iter().enumerate() {
        let id = format!("demo-{at}");
        keep(&id, &exchange(question, "…", "Claude Opus 5.5", &[], false));
        history::pretend(&id, days_ago);
    }
    if demo.starts_with("talk-drawing") {
        let drawing = r##"Voici l'essentiel :

```svg
<svg viewBox="0 0 680 250"><defs><marker id="a" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto"><path d="M0 0 L10 5 L0 10 z" fill="#9b98a8"/></marker></defs><rect x="20" y="20" width="280" height="70" rx="10" fill="#3a3845" stroke="#5d5a6b"/><text x="160" y="50" text-anchor="middle" font-size="15" font-weight="600" fill="#e9e9ef">Application</text><text x="160" y="72" text-anchor="middle" font-size="12" fill="#a6a6b0">Cas d'usage</text><rect x="20" y="160" width="280" height="70" rx="10" fill="#17435a" stroke="#2ba5e3"/><text x="160" y="190" text-anchor="middle" font-size="15" font-weight="600" fill="#e9e9ef">Domaine</text><text x="160" y="212" text-anchor="middle" font-size="12" fill="#a6a6b0">Règles métier</text><line x1="160" y1="90" x2="160" y2="157" stroke="#9b98a8" stroke-width="1.5" marker-end="url(#a)"/><rect x="420" y="160" width="240" height="70" rx="10" fill="#3a3845" stroke="#5d5a6b"/><text x="540" y="201" text-anchor="middle" font-size="15" font-weight="600" fill="#e9e9ef">Infrastructure</text><line x1="420" y1="195" x2="304" y2="195" stroke="#9b98a8" stroke-width="1.5" marker-end="url(#a)"/></svg>
```

Le domaine ne dépend de personne."##;
        keep("demo-drawing", &exchange("Fais-moi un schéma du DDD", drawing, "Claude Opus 5.5", &[], false));
        return Some("demo-drawing".into());
    }
    git.iter().take(if demo == "talk-voice" { 2 } else { 3 }).for_each(|exchange| keep("demo-git", exchange));
    match demo {
        "talk-new" => return None,
        "talk-waiting" => _ = history::ask("demo-git", "Et pour un tag ?", vec![30, 80, 60, 90, 40, 20]),
        _ if demo.starts_with("talk-failed") => history::pretend_failure("demo-git", "Et pour un tag ?"),
        _ => {}
    }
    Some("demo-git".into())
}

#[cfg(test)]
mod tests {
    use super::{ASSISTANTS, initials, logo_of_model, picture, short, site};

    #[test]
    fn a_model_is_known_by_its_mark() {
        assert_eq!((short("Claude Opus 5.5"), logo_of_model("Claude Opus 5.5")), ("Opus 5.5", Some("claude")));
        assert_eq!((short("Gemma"), logo_of_model("Gemma")), ("Gemma", None));
        // Every assistant has a mark: a picture, or initials of its own.
        assert!(ASSISTANTS.iter().all(|a| picture(a.id).is_some() || initials(a.id) != "?"));
        assert!(picture("mistral").is_none() && initials("mistral") != initials("groq"));
    }

    #[test]
    fn a_source_is_known_by_its_site() {
        assert_eq!(site("https://www.git-scm.com/docs?x=1"), "git-scm.com");
        assert_eq!(site("https://fr.wikipedia.org"), "fr.wikipedia.org");
    }
}
