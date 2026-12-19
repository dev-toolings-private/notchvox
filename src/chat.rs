//! The conversations, in the ordinary window: the list on the side, one of them to
//! read, and the place where one types or speaks. A part of `window.rs`.
//!
//! A question spoken keeps the trace of its voice in the margin; a typed one has none.

use gpui_kit::component::input::{Textarea, TextareaState};

use super::*;
use crate::agent::Failure;
use crate::history::{self, Asked, Exchange, Title};
use crate::island::{
    CODE_FONT, Ears, ICON_ALERT, ICON_COPY, ICON_GLOBE, ICON_OPEN, ICON_PASTE, ICON_SEND, ICON_X, Said,
};

/// The column that is read, and the box under it, which sticks out on both sides.
const COLUMN: f32 = 640.0;
const COMPOSER: f32 = 704.0;
/// Room for the traces in the margin: else they go above the question.
const MARGIN: f32 = 130.0;
/// Bars of sound while the user speaks.
const WAVE: usize = 92;
/// Links shown under an answer.
const MAX_SOURCES: usize = 3;

/// What the page needs besides the conversation itself, which is in `history`.
pub(super) struct Chat {
    /// Its name in `history`.
    talk: String,
    question: Entity<TextareaState>,
    wave: VecDeque<f32>,
    scroll: ScrollHandle,
    /// Who answers is being chosen, above the box.
    picking: bool,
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
        let talk = talk.unwrap_or_else(history::new_id);
        let scroll = ScrollHandle::new();
        scroll.scroll_to_bottom();
        Self {
            count: history::view(&talk).exchanges.len(),
            talk,
            question,
            wave: VecDeque::from(vec![0.0; WAVE]),
            scroll,
            picking: false,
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
        (self.chat.picking, self.chat.command_copied, self.list_open) = (false, false, false);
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
        (self.chat.picking, self.chat.problem, self.chat.command_copied) = (false, None, false);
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
        (self.chat.picking, self.chat.problem) = (false, None);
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
        } else if self.chat.picking || self.list_open || self.chat.erasing.is_some() {
            (self.chat.picking, self.list_open, self.chat.erasing) = (false, false, None);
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

    pub(super) fn talk_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let today = history::today();
        let mut day = "";
        let mut lines = Vec::new();
        for (at, title) in history::titles().into_iter().enumerate() {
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

    pub(super) fn talk_page(&self, width: f32, cx: &mut Context<Self>) -> AnyElement {
        let view = history::view(&self.chat.talk);
        let ears = self.island.upgrade().and_then(|island| island.read(cx).ears());
        let margin = width >= COLUMN + 2.0 * MARGIN;
        let side = if width < 500.0 { 24. } else { 40. };
        let composer = self.composer(ears.as_ref(), view.pending.is_some(), cx).into_any_element();
        let column = || div().w_full().max_w(px(COLUMN + 2. * side)).mx_auto().px(px(side));

        if view.is_empty() {
            let (title, height) = if width < 500.0 { (24., 32.) } else { (30., 38.) };
            let keys = self.island.upgrade().and_then(|island| island.read(cx).shortcuts()[1].1);
            let start =
                column().child(Self::heading(title, height).child(t!("talk.start"))).children(keys.map(|keys| {
                    div()
                        .mt(px(8.))
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(px(7.))
                        .text_size(px(15.))
                        .line_height(px(24.))
                        .text_color(ink(0.62))
                        .child(t!("talk.elsewhere"))
                        .child(div().flex().gap(px(4.)).children(keys.iter().map(|key| Island::kbd(key))))
                        .child(t!("talk.and_speak"))
                }));
            return div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .justify_center()
                .pb(px(40.))
                .child(start)
                .child(div().mt(px(26.)).child(composer))
                .into_any_element();
        }

        let last = view.exchanges.len().saturating_sub(1);
        let app = self.island.upgrade().and_then(|island| island.read(cx).writes_in());
        let mut parts: Vec<AnyElement> = Vec::new();
        for (at, exchange) in view.exchanges.iter().enumerate() {
            let app = app.clone().filter(|_| at == last);
            parts.push(
                Self::question(&exchange.question, &exchange.voice, margin, width)
                    .child(Self::answer(&exchange.reply.text))
                    .child(self.foot(at, exchange, app, cx))
                    .into_any_element(),
            );
        }
        if let Some(asked) = &view.pending {
            let waiting = Self::question(&asked.question, &asked.voice, margin, width);
            parts.push(waiting.child(self.waiting(asked)).into_any_element());
        }
        if let Some((asked, failure)) = &view.failed {
            let failed = Self::question(&asked.question, &asked.voice, margin, width);
            parts.push(failed.child(self.failure(failure, cx)).into_any_element());
        }
        let first = parts.len();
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
                    .pt(px(22.))
                    .pb(px(34.))
                    .children(parts.into_iter().enumerate().map(|(at, part)| {
                        // One child per exchange: the scroll goes from one to another.
                        column().when(at + 1 < first, |s| s.pb(px(46.))).child(part)
                    })),
            )
            .child(div().flex_none().pb(px(if width < 500.0 { 16. } else { 26. })).child(composer))
            .into_any_element()
    }

    fn heading(size: f32, height: f32) -> Div {
        div()
            .font_family("Segoe UI Variable Display")
            .font_weight(FontWeight::SEMIBOLD)
            .text_size(px(size))
            .line_height(px(height))
    }

    /// A question, as the title of its answer. Its voice is in the margin when there
    /// is one.
    fn question(text: &str, voice: &[u8], margin: bool, width: f32) -> Div {
        let (size, height) = if width < 500.0 { (18., 25.) } else { (21., 29.) };
        let trace = (!voice.is_empty()).then(|| {
            let bars = voice.iter().map(|level| {
                let tall = 3. + f32::from(*level) / 100. * 27.;
                div().w(px(2.)).h(px(tall)).rounded_full().bg(rgb(color::ACCENT))
            });
            let trace = div().h(px(height)).flex().flex_none().items_center().gap(px(2.)).children(bars);
            if margin { trace.absolute().top_0().right(relative(1.)).mr(px(20.)) } else { trace.mb(px(6.)) }
        });
        div().relative().children(trace).child(Self::heading(size, height).child(text.to_string()))
    }

    fn answer(text: &str) -> impl IntoElement {
        let paragraphs = text.split("\n\n").map(str::trim).filter(|part| !part.is_empty());
        let paragraph = |text: &str| div().flex().flex_col().children(text.lines().map(Self::line_of_answer));
        div()
            .mt(px(12.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .text_size(px(15.))
            .line_height(px(25.))
            .text_color(ink(0.84))
            .children(paragraphs.map(paragraph))
    }

    /// Word by word when there is code in it, so that a command stays in one piece.
    fn line_of_answer(line: &str) -> Div {
        let Some(words) = words(line) else { return div().child(line.to_string()) };
        let words = words.into_iter().map(|word| {
            let parts = word.into_iter().map(|(text, code)| {
                if !code {
                    return div().child(text);
                }
                div()
                    .max_w_full()
                    .px(px(6.))
                    .rounded(px(5.))
                    .bg(ink(0.09))
                    .font_family(CODE_FONT)
                    .text_size(px(13.))
                    .line_height(px(21.))
                    .text_color(ink(1.))
                    .child(text)
            });
            div().max_w_full().flex().items_center().children(parts)
        });
        div().flex().flex_wrap().items_center().gap_x(px(4.)).children(words)
    }

    /// Who answered, from where, and what to do with it.
    fn foot(&self, at: usize, exchange: &Exchange, app: Option<String>, cx: &mut Context<Self>) -> impl IntoElement {
        let item = |name: &'static str, icon: &'static str, tint: Rgba, label: String| {
            div()
                .id((name, at))
                .flex()
                .items_center()
                .gap(px(6.))
                .cursor_pointer()
                .hover(|s| s.text_color(ink(1.)))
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
        let copy = if copied { t!("diagnostic.copied") } else { t!("talk.copy") };
        div()
            .mt(px(14.))
            .flex()
            .flex_wrap()
            .gap_x(px(16.))
            .gap_y(px(6.))
            .text_size(px(12.))
            .line_height(px(18.))
            .text_color(ink(0.52))
            .child(exchange.by.clone())
            .children(sources)
            .child(item("copy-answer", ICON_COPY, ink(DETAIL), copy.into()).on_click(cx.listener(
                move |this, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                    this.chat.copied = Some(at);
                    cx.notify();
                },
            )))
            .children(app.map(|name| {
                item("hand-over", ICON_PASTE, rgb(color::ACCENT), t!("talk.paste_in", name = name))
                    .text_color(ink(1.))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let text = written.clone();
                        let _ = this.island.update(cx, |island, cx| island.hand_over(text, cx));
                    }))
            }))
    }

    fn waiting(&self, asked: &Asked) -> impl IntoElement {
        div()
            .mt(px(14.))
            .flex()
            .items_center()
            .gap(px(10.))
            .text_color(ink(0.62))
            .child(Island::moving_mark(self.ticks as f32 * 0.36))
            .child(t!("bar.answering"))
            .child(div().text_color(ink(0.4)).child(seconds(asked.since.elapsed())))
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

    /// The box under the conversation: the field, or the voice.
    fn composer(&self, ears: Option<&Ears>, waits: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let inside = match ears {
            Some(ears) => self.listening(ears, cx).into_any_element(),
            None => self.typing(waits, cx).into_any_element(),
        };
        let alone = self.island.upgrade().is_some_and(|island| island.read(cx).ends_alone());
        let hint = match ears {
            Some(ears) if !ears.heard.is_empty() => Some(ears.heard.clone()),
            Some(ears) if ears.live && ears.transcribing.is_none() && alone => Some(t!("talk.on_silence").into()),
            Some(_) => None,
            None => self.chat.problem.clone(),
        };
        let wrong = ears.is_none();
        div().w_full().px(px(16.)).child(
            div()
                .relative()
                .w_full()
                .max_w(px(COMPOSER))
                .mx_auto()
                .children(hint.map(|hint| {
                    div().absolute().bottom(relative(1.)).mb(px(10.)).w_full().flex().justify_center().child(
                        Self::quiet(hint)
                            .max_w_full()
                            .px(px(12.))
                            .py(px(5.))
                            .rounded(px(9.))
                            .bg(rgba(0x1b1b20f5))
                            .when(wrong, |s| s.text_color(rgb(color::WARNING))),
                    )
                }))
                .children(self.chat.picking.then(|| self.picker(cx)))
                .child(
                    div()
                        .min_h(px(104.))
                        .flex()
                        .flex_col()
                        .rounded(px(22.))
                        .bg(rgba(0x26262cd9))
                        .border_1()
                        .border_color(ink(0.13))
                        .child(inside),
                ),
        )
    }

    fn typing(&self, waits: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let asking = self.island.upgrade().map(|island| island.read(cx).asking());
        let typed = !self.chat.question.read(cx).value().trim().is_empty();
        let chip = |id: &'static str| {
            div()
                .id(id)
                .h(px(34.))
                .px(px(12.))
                .flex()
                .items_center()
                .gap(px(7.))
                .rounded_full()
                .text_color(ink(0.8))
                .cursor_pointer()
                .hover(|s| s.bg(ink(HOVER)))
        };
        let model = asking.as_ref().map(|asking| {
            let name = asking.name();
            chip("model")
                .min_w_0()
                .when(self.chat.picking, |s| s.bg(ink(HOVER)))
                .child(
                    div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(if name.is_empty() {
                        t!("assistant.who").to_string()
                    } else {
                        name
                    }),
                )
                .child(div().flex_none().text_color(ink(DETAIL)).child(asking.effort_name()))
                .child(svg().path(ICON_OPEN).flex_none().size(px(13.)).text_color(ink(DETAIL)))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.chat.picking = !this.chat.picking;
                    this.chat.problem = None;
                    if this.chat.picking {
                        let _ = this.island.update(cx, |island, cx| island.look_for_assistants(cx));
                    }
                    cx.notify();
                }))
        });
        let web = asking.as_ref().filter(|asking| asking.can_search()).map(|asking| {
            let on = asking.web;
            let tint = if on { rgb(color::ACCENT) } else { ink(DETAIL) };
            chip("web-chip")
                .flex_none()
                .when(!on, |s| s.text_color(ink(DETAIL)))
                .child(svg().path(ICON_GLOBE).size(px(14.)).text_color(tint))
                .child(if on { div().child("Web") } else { div().line_through().child("Web") })
                .on_click(cx.listener(move |this, _, _, cx| {
                    let _ = this.island.update(cx, |island, _| island.set_web(!on));
                    cx.notify();
                }))
        });
        let main = div()
            .id("main")
            .h(px(38.))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(10.))
            .pl(px(15.))
            .pr(px(17.))
            .rounded_full()
            .bg(if waits { ink(0.1) } else { rgba(0x169ad82e) })
            .font_weight(FontWeight::SEMIBOLD)
            .cursor_pointer()
            .hover(move |s| s.bg(if waits { ink(0.16) } else { rgba(0x169ad84d) }));
        let main = match (waits, typed) {
            (true, _) => main
                .child(div().size(px(11.)).rounded(px(3.)).bg(ink(1.)))
                .child(t!("test.stop"))
                .on_click(cx.listener(|this, _, window, cx| this.stop_answer(window, cx))),
            (_, true) => main
                .child(svg().path(ICON_SEND).size(px(15.)).text_color(rgb(color::ACCENT)))
                .child(t!("send.now"))
                .on_click(cx.listener(|this, _, window, cx| this.submit_question(window, cx))),
            _ => main
                .child(Island::mark(color::ACCENT))
                .child(t!("talk.speak"))
                .on_click(cx.listener(|this, _, _, cx| this.speak(cx))),
        };
        div()
            .flex_1()
            .flex()
            .flex_col()
            .justify_between()
            .gap(px(6.))
            .child(
                div()
                    .px(px(10.))
                    .pt(px(9.))
                    .text_size(px(15.))
                    .child(Textarea::new(&self.chat.question).appearance(false).text_size(px(15.))),
            )
            .child(
                div()
                    .px(px(8.))
                    .pb(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .children(model)
                    .children(web)
                    .child(div().flex_1())
                    .child(main),
            )
    }

    fn listening(&self, ears: &Ears, cx: &mut Context<Self>) -> impl IntoElement {
        let round = |id: &'static str| {
            div()
                .id(id)
                .size(px(40.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .hover(|s| s.bg(ink(0.16)))
        };
        let middle = div().flex_1().min_w_0().h(px(66.)).flex().items_center().justify_center().overflow_hidden();
        let middle = match &ears.transcribing {
            Some(by) => middle
                .gap(px(10.))
                .text_color(ink(0.7))
                .child(Island::moving_mark(self.ticks as f32 * 0.36))
                .child(by.map_or(t!("bar.transcribing").to_string(), |name| t!("bar.transcribing_by", name = name))),
            // No bars before the sound: they would say "speak now".
            None if !ears.live => middle.text_color(ink(0.6)).child(t!("bar.starting")),
            None => middle.justify_end().gap(px(3.)).children(self.chat.wave.iter().map(|level| {
                div().w(px(3.)).flex_none().h(px(4. + level * 58.)).rounded_full().bg(rgb(color::ACCENT))
            })),
        };
        let stop = round("stop").bg(ink(0.12)).child(div().size(px(13.)).rounded(px(3.)).bg(ink(1.))).on_click(
            cx.listener(|this, _, _, cx| {
                let _ = this.island.update(cx, |island, cx| island.stop_for_window(cx));
                cx.notify();
            }),
        );
        div()
            .flex_1()
            .px(px(18.))
            .flex()
            .items_center()
            .gap(px(20.))
            .child(
                round("cancel")
                    .child(svg().path(ICON_X).size(px(17.)).text_color(ink(0.75)))
                    .on_click(cx.listener(|this, _, _, cx| this.stop_listening(cx))),
            )
            .child(middle)
            .child(if ears.transcribing.is_none() {
                stop.into_any_element()
            } else {
                // The text stays in the middle.
                div().size(px(40.)).flex_none().into_any_element()
            })
    }

    /// The same choices as in the settings, where the question is asked.
    fn picker(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let lines = self
            .who_answers(cx)
            .into_iter()
            .enumerate()
            .map(|(at, line)| div().when(at > 0, |s| s.border_t_1().border_color(ink(HAIRLINE))).child(line));
        deferred(
            div()
                .id("picker")
                .occlude()
                .absolute()
                .left_0()
                .right_0()
                .bottom(relative(1.))
                .mb(px(8.))
                .max_h(px(380.))
                .overflow_y_scroll()
                .rounded(px(14.))
                .bg(rgb(0x222227))
                .border_1()
                .border_color(ink(0.14))
                .shadow_lg()
                .children(lines),
        )
    }
}

/// What goes between two spaces, in pieces: text, or code between backticks. `None`
/// for a line without code.
fn words(line: &str) -> Option<Vec<Vec<(String, bool)>>> {
    let parts: Vec<&str> = line.split('`').collect();
    if parts.len() < 3 || parts.len().is_multiple_of(2) {
        return None;
    }
    let mut words: Vec<Vec<(String, bool)>> = vec![vec![]];
    for (at, part) in parts.into_iter().enumerate() {
        if at % 2 == 1 {
            words.last_mut()?.push((part.to_string(), true));
            continue;
        }
        for (n, piece) in part.split(' ').enumerate() {
            if n > 0 {
                words.push(vec![]);
            }
            if !piece.is_empty() {
                words.last_mut()?.push((piece.to_string(), false));
            }
        }
    }
    words.retain(|word| !word.is_empty());
    Some(words)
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
    use super::{site, words};

    #[test]
    fn a_command_stays_whole_with_its_full_stop() {
        let piece = |text: &str, code| (text.to_string(), code);
        let cut = words("Lance `git fetch`, puis `ls`.").unwrap();
        assert_eq!(cut[0], [piece("Lance", false)]);
        assert_eq!(cut[1], [piece("git fetch", true), piece(",", false)]);
        assert_eq!(cut[3], [piece("ls", true), piece(".", false)]);
        assert!(words("Aucun code ici.").is_none() && words("Un ` tout seul").is_none());
    }

    #[test]
    fn a_source_is_known_by_its_site() {
        assert_eq!(site("https://www.git-scm.com/docs?x=1"), "git-scm.com");
        assert_eq!(site("https://fr.wikipedia.org"), "fr.wikipedia.org");
    }
}
