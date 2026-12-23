//! Types a text into the focused app: clipboard, Ctrl+V, then the previous
//! clipboard text is given back.

use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail};
use arboard::Clipboard;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
    VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RETURN, VK_RWIN, VK_SHIFT, VK_V,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use crate::config::Config;
use crate::t;

/// On failure the text stays in the clipboard, so the dictation is not lost.
pub fn paste(text: &str, config: &Config) -> anyhow::Result<()> {
    let mut clipboard = Clipboard::new().context(t!("paste.clipboard"))?;
    let previous = clipboard.get_text().ok();
    clipboard.set_text(text).context(t!("paste.clipboard"))?;
    if !other_app_in_front() {
        bail!(t!("paste.no_app"));
    }
    thread::sleep(Duration::from_millis(config.paste_delay_ms));
    wait_for_free_modifiers();
    ctrl_v()?;
    thread::sleep(Duration::from_millis(config.clipboard_restore_ms));
    if let Some(previous) = previous {
        let _ = clipboard.set_text(previous);
    }
    Ok(())
}

/// Presses Enter in the focused app. After `paste`, which waits until the app has
/// read the clipboard: Enter must not overtake the text.
pub fn enter() -> anyhow::Result<()> {
    if !other_app_in_front() {
        bail!(t!("paste.no_app"));
    }
    wait_for_free_modifiers();
    press(&[key(VK_RETURN, KEYBD_EVENT_FLAGS(0)), key(VK_RETURN, KEYEVENTF_KEYUP)])
}

/// For what could not be written where it was meant to go.
pub fn copy(text: &str) -> anyhow::Result<()> {
    Clipboard::new().and_then(|mut clipboard| clipboard.set_text(text)).context(t!("paste.clipboard"))
}

/// False when the island itself, or nothing at all, has the keyboard.
fn other_app_in_front() -> bool {
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid));
        pid != 0 && pid != GetCurrentProcessId()
    }
}

/// The shortcut that ends a dictation may still be held: Ctrl+V would turn into
/// Ctrl+Shift+V.
pub fn wait_for_free_modifiers() {
    let held = || [VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN].iter().any(|k| unsafe { GetAsyncKeyState(k.0.into()) } < 0);
    let start = Instant::now();
    while held() && start.elapsed() < Duration::from_secs(1) {
        thread::sleep(Duration::from_millis(10));
    }
}

fn ctrl_v() -> anyhow::Result<()> {
    let up = KEYEVENTF_KEYUP;
    let down = KEYBD_EVENT_FLAGS(0);
    press(&[key(VK_CONTROL, down), key(VK_V, down), key(VK_V, up), key(VK_CONTROL, up)])
}

fn press(inputs: &[INPUT]) -> anyhow::Result<()> {
    let sent = unsafe { SendInput(inputs, size_of::<INPUT>() as i32) };
    if sent as usize != inputs.len() {
        bail!(t!("paste.refused"));
    }
    Ok(())
}

fn key(key: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: key, dwFlags: flags, ..Default::default() } },
    }
}
