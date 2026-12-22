//! The page of a task being prepared, in the ordinary window: what was said, where it is
//! looked for, and the prompt to read before it goes to the agent. A part of `window.rs`.

use std::path::PathBuf;

use gpui_kit::component::input::{Textarea, TextareaState};

use super::*;
use crate::brief::{Brief, Step, project};
use crate::brief_for::READERS;

pub(super) fn field(window: &mut Window, cx: &mut Context<Control>) -> Entity<TextareaState> {
    let field = cx.new(|cx| TextareaState::new(window, cx).auto_grow(5, 16));
    cx.subscribe(&field, |this, field, event: &InputEvent, cx| {
        if let InputEvent::Change = event {
            let text = field.read(cx).value().to_string();
            // Kept there: the corrections stay when the window closes.
            let _ = this.island.update(cx, |island, _| island.correct_brief(text));
            this.brief_copied = false;
        }
    })
    .detach();
    field
}

impl Control {
    /// Runs 20 times a second. A new text takes its place in the field.
    pub(super) fn follow_brief(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(island) = self.island.upgrade().filter(|_| self.page == Page::Brief) else { return };
        let Some(brief) = island.read(cx).brief() else { return };
        let (shown, looking) = (Some((brief.number, brief.reader.id)), brief.is_looking());
        let text = matches!(brief.step, Step::Ready).then(|| brief.text.clone());
        if looking {
            cx.notify();
        }
        if let Some(text) = text.filter(|_| self.brief_shown != shown) {
            (self.brief_shown, self.brief_copied) = (shown, false);
            self.brief_field.update(cx, |field, cx| field.set_value(text, window, cx));
            cx.notify();
        }
    }

    /// Escape ends the search first. `false` when there is none.
    pub(super) fn stop_brief(&mut self, cx: &mut Context<Self>) -> bool {
        let looks = |island: &Island| island.brief().is_some_and(Brief::is_looking);
        let looking = self.page == Page::Brief && self.island.upgrade().is_some_and(|island| looks(island.read(cx)));
        if looking {
            let _ = self.island.update(cx, |island, cx| island.stop_brief(cx));
            cx.notify();
        }
        looking
    }

    fn look_in(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        self.chat.command_copied = false;
        let _ = self.island.update(cx, |island, cx| island.look_in(folder, cx));
        cx.notify();
    }

    fn choose_folder(&mut self, cx: &mut Context<Self>) {
        let options = PathPromptOptions { files: false, directories: true, multiple: false, prompt: None };
        let chosen = cx.prompt_for_paths(options);
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(folders))) = chosen.await
                && let Some(folder) = folders.into_iter().next()
            {
                let _ = this.update(cx, |control, cx| control.look_in(folder, cx));
            }
        })
        .detach();
    }

    // ---------------------------------------------------------------- render

    pub(super) fn brief_page(&self, cx: &mut Context<Self>) -> Div {
        let page = div().flex().flex_col().gap(px(22.));
        let Some(island) = self.island.upgrade() else { return page };
        let Some(brief) = island.read(cx).brief() else { return page.child(Self::quiet(t!("brief.none"))) };
        // What is needed of it: the page listens to clicks, and cannot hold the island.
        let (task, folder, folders, step) =
            (brief.task.clone(), brief.folder.clone(), brief.folders.clone(), brief.step.clone());
        let (to, reader, corrected) = (brief.to.name(), brief.reader.id, brief.is_corrected());

        let task = Self::line().child(div().flex_1().min_w_0().line_height(px(20.)).child(task));
        let page = page.child(Self::group(t!("brief.task"), vec![task.into_any_element()]));
        match step {
            Step::Finding => page.child(self.searching(t!("brief.finding").into(), None, cx)),
            Step::Looking(since) => {
                let name = folder.as_deref().map(project).unwrap_or_default();
                page.child(self.searching(t!("brief.looking", project = name), Some(since), cx))
            }
            Step::Where => page.child(self.folder_list(&folders, cx)),
            Step::Failed(failure) => {
                let again = folder.clone();
                let retry = cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let Some(folder) = again.clone() {
                        this.look_in(folder, cx);
                    }
                });
                page.child(self.failure(&failure, retry, cx)).child(self.folder_list(&folders, cx))
            }
            Step::Ready => {
                let models = READERS.iter().map(|model| Choice {
                    title: model.name.into(),
                    says: model.says().into(),
                    picked: model.id == reader,
                    in_use: false,
                    dim: false,
                    aside: Aside::Nothing,
                    action: Action::BriefFor(model),
                });
                let more = corrected.then(|| t!("brief.corrected").to_string());
                let models = self.segments(t!("brief.reader"), models.collect(), more, cx);
                page.child(self.ready(folder, to, models, cx))
            }
        }
    }

    fn searching(&self, says: String, since: Option<Instant>, cx: &mut Context<Self>) -> impl IntoElement {
        let turn = Transformation::rotate(radians(self.ticks as f32 * 0.12));
        let circle = svg().path("icons/circle-dashed.svg").flex_none().size(px(14.)).text_color(ink(0.62));
        let line = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .text_color(ink(0.62))
            .child(circle.with_transformation(turn))
            .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(says))
            .children(since.map(|since| div().flex_none().text_color(ink(0.4)).child(seconds(since.elapsed()))))
            .child(div().flex_1())
            .child(Self::button(
                "stop-brief",
                t!("test.stop"),
                false,
                cx.listener(|this, _, _, cx| _ = this.stop_brief(cx)),
            ));
        div().flex().flex_col().gap(px(8.)).child(line).child(Self::quiet(t!("brief.reads")))
    }

    /// Where agents are at work, and any other place.
    fn folder_list(&self, folders: &[PathBuf], cx: &mut Context<Self>) -> Div {
        let mut lines: Vec<AnyElement> = folders
            .iter()
            .enumerate()
            .map(|(at, folder)| {
                let chosen = folder.clone();
                Self::line()
                    .id(("folder", at))
                    .cursor_pointer()
                    .hover(|s| s.bg(ink(HOVER)))
                    .child(svg().path("icons/folder.svg").flex_none().size(px(15.)).text_color(ink(DETAIL)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().font_weight(FontWeight::MEDIUM).child(project(folder)))
                            .child(Self::quiet(folder.display().to_string())),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.look_in(chosen.clone(), cx)))
                    .into_any_element()
            })
            .collect();
        lines.push(
            Self::line()
                .child(div().flex_1().min_w_0().child(Self::quiet(t!("brief.other"))))
                .child(self.choose_button(cx))
                .into_any_element(),
        );
        Self::group(t!("brief.where"), lines).child(Self::quiet(t!("brief.reads")))
    }

    fn choose_button(&self, cx: &mut Context<Self>) -> AnyElement {
        Self::button(
            "choose-folder",
            t!("brief.choose"),
            false,
            cx.listener(|this, _, _, cx| this.choose_folder(cx)),
        )
        .into_any_element()
    }

    fn ready(
        &self,
        folder: Option<PathBuf>,
        to: Option<String>,
        models: AnyElement,
        cx: &mut Context<Self>,
    ) -> Div {
        let text = |this: &Self, cx: &App| this.brief_field.read(cx).value().trim().to_string();
        let card = div()
            .p(px(8.))
            .rounded(px(12.))
            .bg(rgba(color::RAISED))
            .border_1()
            .border_color(rgba(color::BORDER))
            .text_size(px(13.5))
            .line_height(px(21.))
            .child(Textarea::new(&self.brief_field).appearance(false));
        let copy = Self::button(
            "copy-brief",
            if self.brief_copied { t!("diagnostic.copied") } else { t!("brief.copy") },
            to.is_none(),
            cx.listener(move |this, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(text(this, cx)));
                this.brief_copied = true;
                cx.notify();
            }),
        );
        let hand_over = to.is_some().then(|| {
            Self::button(
                "hand-over-brief",
                t!("brief.paste"),
                true,
                cx.listener(move |this, _, _, cx| {
                    let text = text(this, cx);
                    let _ = this.island.update(cx, |island, cx| island.hand_over_brief(text, cx));
                }),
            )
        });
        let where_to = to.map_or(t!("brief.nowhere").into(), |name| t!("brief.goes_to", name = name));
        let actions = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(div().flex_1().min_w_0().child(Self::quiet(where_to)))
            .child(copy)
            .children(hand_over);
        let again = folder.clone();
        let looked = folder.map(|folder| {
            let line = Self::line()
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().font_weight(FontWeight::MEDIUM).child(project(&folder)))
                        .child(Self::quiet(folder.display().to_string())),
                )
                .child(Self::button(
                    "again",
                    t!("brief.again"),
                    false,
                    cx.listener(move |this, _, _, cx| {
                        if let Some(folder) = again.clone() {
                            this.look_in(folder, cx);
                        }
                    }),
                ))
                .child(self.choose_button(cx));
            Self::group(t!("brief.looked"), vec![line.into_any_element()])
        });
        div()
            .flex()
            .flex_col()
            .gap(px(22.))
            .child(Self::group(t!("brief.model"), vec![models]))
            .child(Self::part(t!("brief.text")).child(card).child(actions))
            .children(looked)
    }
}
