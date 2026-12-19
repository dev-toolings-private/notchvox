//! The conversations, in the ordinary window: the list on the side, one of them to
//! read, and the place where one types or speaks. A part of `window.rs`.
//!
//! The surfaces are those of the bar's panel: smoked glass, a raised card to write in,
//! chips, and a white button. The thread and the choice of a model are laid out like
//! T3 Code's (MIT, github.com/pingdotgg/t3code).

use gpui_kit::component::input::{Textarea, TextareaState};

use super::*;
use crate::agent::{Failure, Model};
use crate::answer;
use crate::history::{self, Asked, Exchange, Title};
use crate::island::{
    CODE_FONT, Ears, ICON_ALERT, ICON_COPY, ICON_FAST, ICON_GLOBE, ICON_PASTE, ICON_SEND, ICON_X, Said,
};

/// The column that is read, and the composer under it.
const COLUMN: f32 = 736.0;
/// The list of models, and the efforts beside it.
const PICKER: (f32, f32) = (552.0, 412.0);
const RAIL: f32 = 48.0;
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
    /// Who answers is being chosen: the assistant whose models are shown.
    picking: Option<usize>,
    search: Entity<InputState>,
    /// Words to find in the conversations.
    find: Entity<InputState>,
    /// A click outside just closed that: the same click must not open it again.
    picked_at: Instant,
    /// The conversation whose bin was clicked once.
    erasing: Option<String>,
    /// The answer just copied.
    copied: Option<usize>,
    command_copied: bool,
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
            picking: None,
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
        } else if self.chat.picking.take().is_some() {
            self.focus_question(window, cx);
            cx.notify();
        } else if self.list_open || self.chat.erasing.is_some() {
            (self.list_open, self.chat.erasing) = (false, None);
            cx.notify();
        } else if self.page == Page::Talk {
            self.stop_answer(window, cx);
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
        let new = view.is_empty();
        // What is left above the composer, for the list of models.
        let room = if new { height / 2. - 70. } else { height - TITLE_H - 150. };
        let room = ((width - 2. * side).min(COLUMN), room);
        let composer = self.composer(ears.as_ref(), view.pending.is_some(), view.note, room, cx);
        let column = || div().w_full().max_w(px(COLUMN + 2. * side)).mx_auto().px(px(side));

        if new {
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
            return div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .justify_center()
                .pb(px(48.))
                .child(column().child(start).children(hint))
                .child(column().mt(px(24.)).child(composer))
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
            parts.push(div().child(question).child(self.failure(failure, cx)).into_any_element());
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
            .child(column().flex_none().pb(px(16.)).child(composer))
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

    fn failure(&self, failure: &Failure, cx: &mut Context<Self>) -> impl IntoElement {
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
                cx.listener(|this, _, _, cx| this.retry(cx)),
            )))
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
            None => self.typing(waits, room.0 < 460., cx).into_any_element(),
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
                .children(asking.who.map(|at| logo(ASSISTANTS[at].id, 15.)))
                .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(name))
                .when(!effort.is_empty(), |s| s.child(div().flex_none().text_color(ink(DETAIL)).child(effort)))
                .children((!asking.speed.is_empty()).then(|| Self::zap(13.)))
                .child(svg().path("icons/chevron-down.svg").flex_none().size(px(12.)).text_color(ink(DETAIL)))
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
                    .children(model)
                    .children(web)
                    .child(div().flex_1())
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
        self.chat.search.update(cx, |search, cx| search.set_value("", window, cx));
        let handle = self.chat.search.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        island.update(cx, |island, cx| island.look_for_assistants(cx));
        cx.notify();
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
        // Its efforts and speeds are beside the list: it stays open when there is a choice.
        let more = self.island.upgrade().is_some_and(|island| {
            let asking = island.read(cx).asking();
            asking.efforts().len() > 1 || !asking.speeds().is_empty()
        });
        self.chat.picking = more.then_some(who);
        self.focus_question(window, cx);
        cx.notify();
    }

    fn picker(&self, tab: usize, room: (f32, f32), cx: &mut Context<Self>) -> AnyElement {
        let (width, height) = (PICKER.0.min(room.0), PICKER.1.min(room.1).max(200.));
        let searching = !self.chat.search.read(cx).value().trim().is_empty();
        let head =
            || div().h(px(40.)).flex_none().px(px(12.)).flex().items_center().border_b_1().border_color(ink(0.08));
        let search = head()
            .child(svg().path("icons/search.svg").flex_none().size(px(14.)).text_color(ink(0.45)))
            .child(div().flex_1().min_w_0().child(Input::new(&self.chat.search).appearance(false)));
        let lines = self.model_lines(cx);
        let ready = agent::found().get(tab).is_some_and(|f| f.state == State::Ready);
        let says = match ready {
            _ if searching && lines.is_empty() => t!("picker.nothing").to_string(),
            true => ASSISTANTS[tab].says(),
            false => t!("assistant.unavailable", name = ASSISTANTS[tab].name()),
        };
        let scroll = |id: &'static str| div().id(id).flex_1().min_h_0().overflow_y_scroll().p(px(6.)).flex().flex_col();
        let list = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .border_l_1()
            .border_color(ink(0.08))
            .child(search)
            .child(scroll("offered").gap(px(1.)).children(lines))
            .child(
                div().flex_none().px(px(12.)).py(px(8.)).border_t_1().border_color(ink(0.08)).child(Self::quiet(says)),
            );
        // The efforts are of the model in use, which may not be one of those in sight.
        let asking = self.island.upgrade().map(|island| island.read(cx).asking());
        let whose = asking.and_then(|asking| Some((asking.who?, asking.name()))).map(|(who, name)| {
            let name = short(&name).to_string();
            let name = div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(name);
            let line = div().min_w_0().flex().items_center().gap(px(7.)).text_size(px(13.));
            line.font_weight(FontWeight::MEDIUM).child(logo(ASSISTANTS[who].id, 14.)).child(name)
        });
        let efforts = div()
            .w(px(if width < 480. { 124. } else { 176. }))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .bg(ink(0.03))
            .border_l_1()
            .border_color(ink(0.08))
            .child(head().gap(px(7.)).children(whose))
            .child(scroll("efforts").gap(px(1.)).children(self.effort_lines(cx)).children(self.speed_lines(cx)));
        let rail = scroll("rail").flex_none().w(px(RAIL)).h_full().gap(px(2.)).children(self.rail(tab, cx));
        deferred(
            div()
                .id("picker")
                .occlude()
                .absolute()
                .left_0()
                .bottom(relative(1.))
                .mb(px(8.))
                .w(px(width))
                .h(px(height))
                .flex()
                .overflow_hidden()
                .rounded(px(12.))
                .bg(rgb(POPUP))
                .border_1()
                .border_color(ink(0.12))
                .shadow_lg()
                .child(rail)
                .child(list)
                .child(efforts)
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    (this.chat.picking, this.chat.picked_at) = (None, Instant::now());
                    cx.notify();
                })),
        )
        .into_any_element()
    }

    /// The marks of the assistants that are there.
    fn rail(&self, tab: usize, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let found = agent::found();
        let ready = |at: usize| found.get(at).is_some_and(|f| f.state == State::Ready);
        let who = self.island.upgrade().and_then(|island| island.read(cx).asking().who);
        let button = |at: usize| {
            let here = tab == at;
            div()
                .id(("who", at))
                .size(px(36.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .cursor_pointer()
                .when(!ready(at), |s| s.opacity(0.4))
                .when(here, |s| s.bg(ink(0.12)))
                .when(!here, |s| s.hover(|s| s.bg(ink(0.07))))
                .relative()
                .child(logo(ASSISTANTS[at].id, 19.))
                // The same maker may answer with an account or with a key.
                .children(ASSISTANTS[at].by_key().then(|| {
                    let key = svg().path("icons/key-round.svg").size(px(9.)).text_color(ink(0.9));
                    let badge = div().absolute().right(px(3.)).bottom(px(3.)).size(px(13.)).rounded_full();
                    badge.bg(rgb(0x3a3a40)).flex().items_center().justify_center().child(key)
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.chat.picking = Some(at);
                    this.chat.search.update(cx, |search, cx| search.set_value("", window, cx));
                    cx.notify();
                }))
                .into_any_element()
        };
        Self::assistants_there(who).into_iter().map(button).collect()
    }

    fn model_lines(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(asking) = self.island.upgrade().map(|island| island.read(cx).asking()) else { return vec![] };
        let line = |(at, (who, model)): (usize, (usize, Model))| {
            let here = model.id == asking.model && asking.who == Some(who);
            let group = agent::group_name(&model.group);
            let name = short(&model.name).to_string();
            Self::picker_line(("offered", at))
                .child(logo(ASSISTANTS[who].id, 15.))
                .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(name))
                .children(here.then(Self::check))
                .child(div().flex_1())
                .when(!group.is_empty(), |s| {
                    s.child(div().flex_none().text_size(px(11.5)).text_color(ink(0.4)).child(group))
                })
                .on_click(cx.listener(move |this, _, window, cx| this.pick_model(who, model.id.clone(), window, cx)))
                .into_any_element()
        };
        self.offered(cx).into_iter().take(MAX_MODELS).enumerate().map(line).collect()
    }

    fn effort_lines(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(asking) = self.island.upgrade().map(|island| island.read(cx).asking()) else { return vec![] };
        let efforts = asking.efforts();
        if efforts.is_empty() {
            return vec![Self::quiet(t!("picker.no_effort")).px(px(8.)).py(px(6.)).into_any_element()];
        }
        let line = |one: &'static agent::Effort| {
            Self::picker_line(one.id)
                .child(div().flex_1().min_w_0().child(one.name()))
                .children((one.id == asking.effort).then(Self::check))
                .on_click(cx.listener(move |this, _, window, cx| {
                    let _ = this.island.update(cx, |island, cx| {
                        island.apply(Action::Effort(one.id));
                        cx.notify();
                    });
                    this.chat.picking = None;
                    this.focus_question(window, cx);
                    cx.notify();
                }))
                .into_any_element()
        };
        let title = Self::quiet(t!("window.effort")).flex_none().px(px(8.)).pt(px(2.)).pb(px(2.));
        std::iter::once(title.into_any_element()).chain(efforts.into_iter().map(line)).collect()
    }

    /// Faster, and what it costs: before the click, not after.
    fn speed_lines(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(asking) = self.island.upgrade().map(|island| island.read(cx).asking()) else { return vec![] };
        let (Some(who), speeds) = (asking.who, asking.speeds()) else { return vec![] };
        if speeds.is_empty() {
            return vec![];
        }
        let line = |speed: &'static str| {
            let fast = !speed.is_empty();
            Self::picker_line(ElementId::Name(format!("speed-{speed}").into()))
                .children(fast.then(|| Self::zap(13.)))
                .child(div().flex_1().min_w_0().child(agent::speed_name(speed)))
                .children((speed == asking.speed).then(Self::check))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let _ = this.island.update(cx, |island, cx| {
                        island.apply(Action::Speed(speed));
                        cx.notify();
                    });
                    cx.notify();
                }))
                .into_any_element()
        };
        let title = Self::quiet(t!("speed.title")).px(px(8.)).pb(px(2.));
        let title = div().flex_none().mt(px(6.)).pt(px(8.)).border_t_1().border_color(ink(0.08)).child(title);
        let price = Self::quiet(ASSISTANTS[who].speed_says()).flex_none().px(px(8.)).pt(px(4.)).text_size(px(11.5));
        let price = price.line_height(px(16.));
        let lines = std::iter::once("").chain(speeds).map(line);
        std::iter::once(title.into_any_element()).chain(lines).chain([price.into_any_element()]).collect()
    }

    /// Speed is paid for: its mark has the colour of a warning.
    fn zap(size: f32) -> Svg {
        svg().path(ICON_FAST).flex_none().size(px(size)).text_color(rgb(color::WARNING))
    }

    fn check() -> Svg {
        svg().path("icons/check.svg").flex_none().size(px(14.)).text_color(ink(1.))
    }

    fn picker_line(id: impl Into<ElementId>) -> Stateful<Div> {
        div()
            .id(id)
            .h(px(32.))
            .flex_none()
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(8.))
            .rounded(px(6.))
            .text_size(px(13.))
            .cursor_pointer()
            .hover(|s| s.bg(ink(0.09)))
    }
}

/// The mark of an assistant, by its id. A key or a server has a plain icon.
fn logo(id: &str, size: f32) -> Svg {
    let (path, tint) = match id {
        "claude" => ("logos/claude.svg", rgb(0xd97757)),
        "codex" | "openai" => ("logos/openai.svg", ink(0.95)),
        "grok" => ("logos/grok.svg", ink(0.95)),
        "opencode" => ("logos/opencode.svg", ink(0.95)),
        "serveur" => ("icons/server.svg", ink(0.8)),
        _ => ("icons/key-round.svg", ink(0.8)),
    };
    svg().path(path).flex_none().size(px(size)).text_color(tint)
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

/// Sample conversations for `MURMURE_DEMO=talk…`, and the one to show.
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
    use super::{logo_of_model, short, site};

    #[test]
    fn a_model_is_known_by_its_mark() {
        assert_eq!((short("Claude Opus 5.5"), logo_of_model("Claude Opus 5.5")), ("Opus 5.5", Some("claude")));
        assert_eq!((short("Gemma"), logo_of_model("Gemma")), ("Gemma", None));
    }

    #[test]
    fn a_source_is_known_by_its_site() {
        assert_eq!(site("https://www.git-scm.com/docs?x=1"), "git-scm.com");
        assert_eq!(site("https://fr.wikipedia.org"), "fr.wikipedia.org");
    }
}
