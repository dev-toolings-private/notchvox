// No console window in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod acp;
mod agent;
mod audio;
mod cloud;
mod config;
mod context;
mod glass;
mod history;
mod i18n;
mod island;
mod journal;
mod keys;
mod mouse;
mod orca;
mod output;
mod paste;
mod place;
mod places;
mod polish;
mod speech;
mod tools;
mod tray;
mod voice;
mod win;
mod window;

use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::*;

use crate::island::Island;

fn main() {
    // Two islands would both hear the dictation key and paste twice.
    let lock = std::fs::File::create(std::env::temp_dir().join("murmure.lock"));
    if lock.as_ref().is_ok_and(|file| file.try_lock().is_err()) {
        eprintln!("murmure: déjà lancé");
        return;
    }
    gpui_kit::application().with_assets(gpui_kit::assets::AllAssets).run(|cx| {
        gpui_kit::init(cx);
        Theme::change(ThemeMode::Dark, None, cx);
        // The island draws its own surfaces; the window itself stays see-through.
        Theme::update(cx, |theme| {
            theme.background = transparent_black();
            theme.caret = rgb(0x169ad8).into();
        });

        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds {
                origin: point(px(0.), px(0.)),
                size: size(px(520.), px(560.)),
            })),
            titlebar: None,
            kind: WindowKind::PopUp,
            focus: false,
            show: true,
            is_movable: false,
            is_resizable: false,
            is_minimizable: false,
            window_background: WindowBackgroundAppearance::Transparent,
            // The island never takes focus (it must not steal it), and GPUI
            // caps unfocused windows at ~30 fps by default: animations would stutter.
            inactive_frame_interval: None,
            app_id: Some("murmure".into()),
            ..Default::default()
        };
        gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Island::new(window, cx)))
            .detach_and_log_err(cx);
    });
}
