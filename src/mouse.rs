//! A mouse button that dictates, wherever the mouse is.
//!
//! Windows has no global shortcut for mouse buttons, only a hook that sees every
//! mouse event first. It is installed while a button is chosen, on a thread of its
//! own that does nothing else: a slow hook would slow the mouse down. The chosen
//! button no longer reaches the other apps; everything else goes through untouched.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, MSG, MSLLHOOKSTRUCT, PostThreadMessageW, SetWindowsHookExW, UnhookWindowsHookEx,
    WH_MOUSE_LL, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_QUIT, WM_XBUTTONDOWN, WM_XBUTTONUP,
};

use crate::{journal, t};

/// As in `config.toml`. The place in the list, plus one, is the number used below.
pub const BUTTONS: [&str; 3] = ["back", "forward", "middle"];
const NONE: u32 = 0;
const MIDDLE: u32 = 3;

static WATCHED: AtomicU32 = AtomicU32::new(NONE);
/// The button whose press was kept from the other apps: its release must be too.
static HELD: AtomicU32 = AtomicU32::new(NONE);
static EVENTS: OnceLock<Sender<bool>> = OnceLock::new();
/// The thread of the hook, while there is one.
static HOOK: Mutex<Option<u32>> = Mutex::new(None);

pub struct Mouse(Receiver<bool>);

impl Mouse {
    /// Once: there is one mouse.
    pub fn new(button: &str) -> Self {
        let (tx, rx) = channel();
        let _ = EVENTS.set(tx);
        watch(button);
        Self(rx)
    }

    /// `true` when the button goes down, `false` when it comes back up.
    pub fn try_recv(&self) -> Option<bool> {
        self.0.try_recv().ok()
    }
}

/// Changes the button. Anything that is not in `BUTTONS` watches nothing.
pub fn watch(button: &str) {
    let wanted = BUTTONS.iter().position(|b| *b == button).map_or(NONE, |at| at as u32 + 1);
    WATCHED.store(wanted, Ordering::SeqCst);
    let mut hook = HOOK.lock().unwrap();
    match *hook {
        None if wanted != NONE => *hook = start(),
        Some(thread) if wanted == NONE => {
            // SAFETY: no precondition. The thread leaves its loop and takes the hook away.
            let _ = unsafe { PostThreadMessageW(thread, WM_QUIT, WPARAM(0), LPARAM(0)) };
            *hook = None;
        }
        _ => {}
    }
}

/// The thread of the new hook, once it is in place.
fn start() -> Option<u32> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        // SAFETY: `seen` has the signature Windows expects and lives as long as the
        // program. `message` outlives the calls that fill it.
        unsafe {
            let module = GetModuleHandleW(None).unwrap_or_default();
            let hook = match SetWindowsHookExW(WH_MOUSE_LL, Some(seen), Some(module.into()), 0) {
                Ok(hook) => hook,
                Err(err) => {
                    journal::note(t!("journal.mouse", error = err.message()));
                    return;
                }
            };
            let _ = tx.send(GetCurrentThreadId());
            let mut message = MSG::default();
            // Windows calls the hook from inside this wait.
            while GetMessageW(&mut message, None, 0, 0).as_bool() {}
            let _ = UnhookWindowsHookEx(hook);
        }
    });
    rx.recv().ok()
}

unsafe extern "system" fn seen(code: i32, event: WPARAM, info: LPARAM) -> LRESULT {
    if code >= 0 {
        // SAFETY: for this hook, Windows passes a valid `MSLLHOOKSTRUCT`.
        let data = unsafe { (*(info.0 as *const MSLLHOOKSTRUCT)).mouseData };
        if let Some((button, down)) = button_of(event.0 as u32, data)
            && take(button, down)
        {
            return LRESULT(1);
        }
    }
    // SAFETY: the arguments are the ones received.
    unsafe { CallNextHookEx(None, code, event, info) }
}

/// Which button an event is about, and whether it went down.
fn button_of(event: u32, data: u32) -> Option<(u32, bool)> {
    let side = || Some(data >> 16).filter(|side| matches!(side, 1 | 2));
    match event {
        WM_XBUTTONDOWN => side().map(|button| (button, true)),
        WM_XBUTTONUP => side().map(|button| (button, false)),
        WM_MBUTTONDOWN => Some((MIDDLE, true)),
        WM_MBUTTONUP => Some((MIDDLE, false)),
        _ => None,
    }
}

/// Tells the bar about the chosen button. `true` when the event is ours alone.
fn take(button: u32, down: bool) -> bool {
    let ours = if down {
        let ours = WATCHED.load(Ordering::SeqCst) == button;
        if ours {
            HELD.store(button, Ordering::SeqCst);
        }
        ours
    } else {
        HELD.compare_exchange(button, NONE, Ordering::SeqCst, Ordering::SeqCst).is_ok()
    };
    if ours && let Some(events) = EVENTS.get() {
        let _ = events.send(down);
    }
    ours
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_chosen_button_is_kept_from_the_apps() {
        let side = |n: u32| n << 16;
        assert_eq!(button_of(WM_XBUTTONDOWN, side(1)), Some((1, true)));
        assert_eq!(button_of(WM_MBUTTONUP, 0), Some((MIDDLE, false)));
        // A move, or a button this mouse driver made up.
        assert_eq!(button_of(0x0200, 0), None);
        assert_eq!(button_of(WM_XBUTTONDOWN, side(7)), None);

        WATCHED.store(1, Ordering::SeqCst);
        assert!(take(1, true) && !take(2, true));
        // Changed while it is down: its release still belongs to us, and only it.
        WATCHED.store(NONE, Ordering::SeqCst);
        assert!(!take(2, false) && take(1, false) && !take(1, false));
        assert!(!take(1, true));
    }
}
