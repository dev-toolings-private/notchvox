// No console window in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod acp;
mod agent;
mod answer;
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
mod viewer;
mod voice;
mod win;
mod window;

use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::*;

use crate::island::Island;

/// The icons of GPUI Kit, and the marks of the assistants. Those come from T3 Code
/// (MIT, github.com/pingdotgg/t3code) and belong to their owners.
struct Icons;

impl AssetSource for Icons {
    fn load(&self, path: &str) -> Result<Option<std::borrow::Cow<'static, [u8]>>> {
        let logo: &[u8] = match path {
            "logos/claude.svg" => include_bytes!("../assets/logos/claude.svg"),
            "logos/openai.svg" => include_bytes!("../assets/logos/openai.svg"),
            "logos/grok.svg" => include_bytes!("../assets/logos/grok.svg"),
            "logos/opencode.svg" => include_bytes!("../assets/logos/opencode.svg"),
            _ => return gpui_kit::assets::AllAssets.load(path),
        };
        Ok(Some(logo.into()))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        gpui_kit::assets::AllAssets.list(path)
    }
}

fn main() {
    // Two islands would both hear the dictation key and paste twice.
    let lock = std::fs::File::create(std::env::temp_dir().join("murmure.lock"));
    if lock.as_ref().is_ok_and(|file| file.try_lock().is_err()) {
        eprintln!("murmure: déjà lancé");
        return;
    }
    gpui_kit::application().with_assets(Icons).run(|cx| {
        gpui_kit::init(cx);
        cx.set_reduce_motion(!win::animates());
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
        gpui_kit::open_window(options, cx, |window, cx| cx.new(|cx| Island::new(window, cx))).detach_and_log_err(cx);
    });
}
