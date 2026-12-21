//! The icon by the clock: the way back to Notchvox when its window is closed.

use crate::t;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSMICON};

/// What the user asked for.
pub enum Wish {
    Window,
    Diagnostic,
    Quit,
}

pub struct Tray {
    // Dropping it takes the icon away.
    _icon: TrayIcon,
    window: MenuItem,
    diagnostic: MenuItem,
    quit: MenuItem,
}

impl Tray {
    /// On the thread that runs the windows: the icon gets its clicks from there.
    pub fn new(tooltip: &str) -> anyhow::Result<Self> {
        let window = MenuItem::new(t!("tray.open"), true, None);
        let diagnostic = MenuItem::new(t!("window.diagnostic"), true, None);
        let quit = MenuItem::new(t!("tray.quit"), true, None);
        let menu = Menu::with_items(&[&window, &diagnostic, &PredefinedMenuItem::separator(), &quit])?;
        // SAFETY: no precondition.
        let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16) as u32;
        let icon = TrayIconBuilder::new()
            .with_tooltip(tooltip)
            .with_icon(Icon::from_resource(1, Some((size, size)))?)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build()?;
        Ok(Self { _icon: icon, window, diagnostic, quit })
    }

    pub fn translate(&self) {
        self.window.set_text(t!("tray.open"));
        self.diagnostic.set_text(t!("window.diagnostic"));
        self.quit.set_text(t!("tray.quit"));
    }

    pub fn try_recv(&self) -> Option<Wish> {
        while let Ok(event) = TrayIconEvent::receiver().try_recv() {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                return Some(Wish::Window);
            }
        }
        while let Ok(event) = MenuEvent::receiver().try_recv() {
            for (item, wish) in
                [(&self.window, Wish::Window), (&self.diagnostic, Wish::Diagnostic), (&self.quit, Wish::Quit)]
            {
                if event.id() == item.id() {
                    return Some(wish);
                }
            }
        }
        None
    }
}
