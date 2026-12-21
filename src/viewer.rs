//! A drawing on its own, as large as the screen lets it: a window of Notchvox, with the
//! same glass. Escape closes it.

use std::sync::Arc;

use gpui_kit::*;

use crate::island::{Island, color};
use crate::win::{self, Hwnd};
use crate::{journal, t};

const TITLE_H: f32 = 40.0;
const MARGIN: f32 = 28.0;

/// `size` is the drawing's own.
pub fn open(image: Arc<Image>, size: (f32, f32), cx: &mut App) {
    let screen = cx.primary_display().map_or((1280., 720.), |display| {
        let room = display.visible_bounds().size;
        (f32::from(room.width), f32::from(room.height))
    });
    // Larger than in the conversation, never larger than the screen.
    let most = (screen.0 * 0.86 - 2. * MARGIN, screen.1 * 0.86 - TITLE_H - MARGIN);
    let scale = (most.0 / size.0).min(most.1 / size.1).min(1.7);
    let (w, h) = (size.0 * scale + 2. * MARGIN, size.1 * scale + TITLE_H + MARGIN);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(None, gpui_kit::size(px(w), px(h)), cx)),
        window_min_size: Some(gpui_kit::size(px(320.), px(240.))),
        titlebar: Some(TitlebarOptions {
            title: Some(t!("drawing.title").into()),
            appears_transparent: true,
            ..Default::default()
        }),
        window_background: win::background(),
        focus: std::env::var_os("NOTCHVOX_DEMO").is_none(),
        app_id: Some("notchvox".into()),
        ..Default::default()
    };
    let opening = gpui_kit::open_window(options, cx, move |window, cx| {
        cx.new(|cx| {
            if let Some(hwnd) = Hwnd::from_window(window) {
                hwnd.dress();
                // The conversation it comes from stays above other windows too.
                hwnd.keep_on_top(true);
            }
            let focus = cx.focus_handle();
            window.focus(&focus, cx);
            Viewer { image, size, focus }
        })
    });
    cx.spawn(async move |_| {
        if let Err(err) = opening.await {
            journal::note(t!("drawing.not_opened", error = err));
        }
    })
    .detach();
}

struct Viewer {
    image: Arc<Image>,
    size: (f32, f32),
    focus: FocusHandle,
}

impl Render for Viewer {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let room = window.viewport_size();
        let room = (f32::from(room.width) - 2. * MARGIN, f32::from(room.height) - TITLE_H - MARGIN);
        let scale = (room.0 / self.size.0).min(room.1 / self.size.1).max(0.1);
        let title = div()
            .h(px(TITLE_H))
            .flex_none()
            .flex()
            .items_center()
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .pl(px(16.))
                    .flex()
                    .items_center()
                    .gap(px(9.))
                    .text_size(px(12.5))
                    .text_color(rgb(color::MUTED_FG))
                    .child(Island::mark(color::MUTED_FG))
                    .child(t!("drawing.title"))
                    .window_control_area(WindowControlArea::Drag),
            )
            .child(close_button().mr(px(8.)));
        div()
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .font_family("Segoe UI Variable Text")
            .bg(win::smoked_glass())
            .on_key_down(|event, window, _| {
                if event.keystroke.key == "escape" {
                    window.remove_window();
                }
            })
            .child(title)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .pb(px(MARGIN))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(img(self.image.clone()).w(px(self.size.0 * scale)).h(px(self.size.1 * scale))),
            )
    }
}

/// For the windows that do without Windows' own buttons.
pub fn close_button() -> Stateful<Div> {
    div()
        .id("close-panel")
        .size(px(30.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .cursor_pointer()
        .hover(|s| s.bg(rgba(color::SECONDARY)))
        .child(svg().path("icons/x.svg").size(px(16.)).text_color(rgb(color::MUTED_FG)))
        .on_click(|_, window, _| window.remove_window())
}
