//! What the user is writing in: focused app, window title, text around the caret.
//! Sent with a dictation so the server can spell names like the document does.
//!
//! Private by construction:
//! - read only when the dictation key goes down;
//! - password fields and `context_exclude` apps (password managers, terminals)
//!   give the app name only;
//! - token-looking strings are blanked; the content is never logged or stored;
//! - the server keeps title and text away from a cloud LLM unless told otherwise.

use std::sync::Mutex;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

use serde::Serialize;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationElement, IUIAutomationTextPattern,
    IUIAutomationTextRange, IUIAutomationTreeWalker, IUIAutomationValuePattern, TextPatternRangeEndpoint_End,
    TextPatternRangeEndpoint_Start, TextUnit_Character, UIA_IsEnabledPropertyId, UIA_TextPatternId,
    UIA_ValuePatternId,
};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId};
use windows::core::{Interface, PWSTR, Result};

use crate::config::Config;

/// Characters kept on each side of the caret. The server cuts at the same sizes.
const MAX_BEFORE: i32 = 1200;
const MAX_AFTER: i32 = 300;

/// How long key release waits for a capture that is still running. It starts at
/// key-down, so it is normally done long before.
const GRACE: Duration = Duration::from_millis(120);

/// A frozen target app must not keep the capture thread alive for long.
const UIA_TIMEOUT_MS: u32 = 500;

// No `Debug`: this must not end up in a log line by accident.
#[derive(Clone, Default, PartialEq, Serialize)]
pub struct AppContext {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub app: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub before: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub after: String,
}

/// A capture running on its own thread, so a frozen app cannot hold the recording.
pub struct Pending(Option<Receiver<AppContext>>);

pub fn begin(config: &Config) -> Pending {
    if !config.context_app {
        return Pending(None);
    }
    // Excluding an app also needs its name, so the text depends on `context_app`.
    let with_text = config.context_text;
    let exclude = config.context_exclude.clone();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        if let Some(context) = capture(with_text, &exclude) {
            let _ = tx.send(context);
        }
    });
    Pending(Some(rx))
}

impl Pending {
    pub fn finish(self) -> Option<AppContext> {
        self.0?.recv_timeout(GRACE).ok()
    }
}

pub fn is_excluded(app: &str, exclude: &[String]) -> bool {
    exclude.iter().any(|e| e.trim().to_lowercase() == app.to_lowercase())
}

/// Blank API keys, tokens and hashes. Keeps every other character as is.
pub fn redact(text: &str) -> String {
    text.split_inclusive(char::is_whitespace)
        .map(|chunk| {
            let word = chunk.trim_end();
            if looks_secret(word) { format!("…{}", &chunk[word.len()..]) } else { chunk.to_string() }
        })
        .collect()
}

fn looks_secret(word: &str) -> bool {
    let len = word.chars().count();
    let digit = word.chars().any(|c| c.is_ascii_digit());
    let alpha = word.chars().any(char::is_alphabetic);
    len >= 40 || (len >= 20 && digit && alpha)
}

pub struct Com;

impl Com {
    pub fn init() -> Option<Self> {
        // SAFETY: balanced by CoUninitialize in Drop, on the same thread.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok().then_some(Self)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: only built after a successful CoInitializeEx.
        unsafe { CoUninitialize() }
    }
}

fn capture(with_text: bool, exclude: &[String]) -> Option<AppContext> {
    let (app, title) = foreground()?;
    let mut ctx = AppContext { app, ..Default::default() };
    if !with_text || is_excluded(&ctx.app, exclude) {
        return Some(ctx);
    }
    let Some(_com) = Com::init() else {
        return Some(ctx);
    };
    if let Ok((host, text)) = focused_text(exclude) {
        // Store apps run inside ApplicationFrameHost: trust the real process.
        if let Some(host) = host.filter(|h| *h != ctx.app) {
            if is_excluded(&host, exclude) {
                return Some(ctx);
            }
            if ctx.app == "applicationframehost.exe" {
                ctx.app = host;
            }
        }
        if let Some((before, after)) = text {
            ctx.title = redact(&title);
            ctx.before = redact(&before);
            ctx.after = redact(&after);
        }
    }
    Some(ctx)
}

fn foreground() -> Option<(String, String)> {
    // SAFETY: plain queries on a window handle; a stale handle returns 0.
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_invalid() {
            return None;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == std::process::id() {
            return None;
        }
        let mut buf = [0u16; 512];
        let n = GetWindowTextW(hwnd, &mut buf).max(0) as usize;
        Some((process_name(pid)?, String::from_utf16_lossy(&buf[..n])))
    }
}

pub fn process_name(pid: u32) -> Option<String> {
    // SAFETY: the handle is checked, then closed; the buffer outlives the call.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(process);
        ok.ok()?;
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        path.rsplit('\\').next().map(str::to_lowercase)
    }
}

pub fn automation() -> Result<IUIAutomation> {
    // While a first thread sets UI Automation up, any other is refused (E_FAIL). Part of
    // that only happens at the first condition, so one is made here, for nothing.
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|err| err.into_inner());
    // SAFETY: COM is initialised on this thread (`Com` guard held by the caller).
    unsafe {
        let uia: IUIAutomation = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        if let Ok(uia2) = uia.cast::<IUIAutomation2>() {
            let _ = uia2.SetConnectionTimeout(UIA_TIMEOUT_MS);
            let _ = uia2.SetTransactionTimeout(UIA_TIMEOUT_MS);
        }
        uia.CreatePropertyCondition(UIA_IsEnabledPropertyId, &VARIANT::from(true))?;
        Ok(uia)
    }
}

/// What the focused terminal shows right now. Only `place.rs` reads it, to look for
/// an agent: it is never sent, logged nor kept. Not to be called from the UI thread.
pub fn screen() -> Option<String> {
    let _com = Com::init()?;
    // SAFETY: COM calls on interfaces owned by this thread.
    unsafe {
        let element = automation().ok()?.GetFocusedElement().ok()?;
        let pattern = element.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId).ok()?;
        let ranges = pattern.GetVisibleRanges().ok()?;
        let mut screen = String::new();
        for at in 0..ranges.Length().ok()? {
            screen += &String::from_utf16_lossy(&ranges.GetElement(at).ok()?.GetText(-1).ok()?);
        }
        Some(screen)
    }
}

/// A terminal drawn by xterm.js inside another app: Orca, VS Code, a web page.
#[derive(Debug, PartialEq)]
pub struct Embedded {
    /// What the app calls the field. VS Code names the program in it.
    pub name: String,
    /// The title Orca writes above it.
    pub title: Option<String>,
}

/// The terminal the user is writing in, when it is a part of another app. Not to be
/// called from the UI thread.
pub fn embedded_terminal() -> Option<Embedded> {
    let _com = Com::init()?;
    // SAFETY: COM calls on interfaces owned by this thread.
    unsafe {
        let uia = automation().ok()?;
        embedded(&uia.GetFocusedElement().ok()?, &uia.ControlViewWalker().ok()?)
    }
}

/// xterm.js gives its field this name everywhere; the rest is how Orca lays it out.
const FIELD: &str = "xterm-helper-textarea";

fn embedded(field: &IUIAutomationElement, walker: &IUIAutomationTreeWalker) -> Option<Embedded> {
    let has = |element: &IUIAutomationElement, class: &str| {
        // SAFETY: plain query on an interface owned by this thread.
        let classes =
            unsafe { element.CurrentClassName() }.map(|name| String::from_utf16_lossy(&name)).unwrap_or_default();
        classes.split(' ').any(|name| name == class)
    };
    if !has(field, FIELD) {
        return None;
    }
    // SAFETY: COM calls on interfaces owned by this thread.
    let title = || unsafe {
        let mut pane = field.clone();
        for _ in 0..6 {
            pane = walker.GetParentElement(&pane).ok()?;
            if has(&pane, "pane") {
                break;
            }
        }
        let place = pane.CurrentBoundingRectangle().ok()?;
        // The terminal may be split: the title of this pane is the closest to its top.
        let mut closest: Option<(i32, String)> = None;
        let mut next = walker.GetFirstChildElement(&walker.GetParentElement(&pane).ok()?).ok();
        while let Some(element) = next {
            if has(&element, "pane-title-text") {
                let its = element.CurrentBoundingRectangle().ok()?;
                let beside = its.left >= place.right || its.right <= place.left;
                let away = (its.top - place.top).abs();
                if !beside && closest.as_ref().is_none_or(|(known, _)| away < *known) {
                    closest = Some((away, String::from_utf16_lossy(&element.CurrentName().ok()?)));
                }
            }
            next = walker.GetNextSiblingElement(&element).ok();
        }
        closest.map(|(_, title)| title)
    };
    // SAFETY: as above.
    let name = unsafe { field.CurrentName() }.map(|name| String::from_utf16_lossy(&name)).unwrap_or_default();
    Some(Embedded { name, title: title() })
}

type Around = Option<(String, String)>;

fn focused_text(exclude: &[String]) -> Result<(Option<String>, Around)> {
    // SAFETY: COM calls on interfaces owned by this thread.
    unsafe {
        let element = automation()?.GetFocusedElement()?;
        let host = process_name(element.CurrentProcessId()? as u32);
        if host.as_deref().is_some_and(|h| is_excluded(h, exclude)) {
            return Ok((host, None));
        }
        Ok((host, around_caret(&element)?))
    }
}

/// Text before and after the caret. `None` when the field must not or cannot be read.
fn around_caret(element: &IUIAutomationElement) -> Result<Around> {
    // SAFETY: COM calls on interfaces owned by this thread.
    unsafe {
        if element.CurrentIsPassword()?.as_bool() {
            return Ok(None);
        }
        if let Ok(pattern) = element.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
            && let Ok(ranges) = pattern.GetSelection()
            && ranges.Length()? > 0
        {
            return split_at(&ranges.GetElement(0)?, &pattern.DocumentRange()?);
        }
        // Simple fields without a caret position: people mostly dictate at the end.
        if let Ok(pattern) = element.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) {
            let value = String::from_utf16_lossy(&pattern.CurrentValue()?);
            let skip = value.chars().count().saturating_sub(MAX_BEFORE as usize);
            return Ok(Some((value.chars().skip(skip).collect(), String::new())));
        }
        Ok(None)
    }
}

/// The selection itself is left out: the dictation replaces it.
///
/// `field` bounds the result. Chromium ranges walk the whole page, so without
/// it the text of the neighbouring fields would come along.
fn split_at(selection: &IUIAutomationTextRange, field: &IUIAutomationTextRange) -> Result<Around> {
    // SAFETY: COM calls on interfaces owned by this thread.
    unsafe {
        let (start, end) = (TextPatternRangeEndpoint_Start, TextPatternRangeEndpoint_End);
        if selection.CompareEndpoints(start, field, start)? < 0 || selection.CompareEndpoints(end, field, end)? > 0 {
            return Ok(None);
        }
        let before = selection.Clone()?;
        before.MoveEndpointByRange(end, selection, start)?;
        before.MoveEndpointByUnit(start, TextUnit_Character, -MAX_BEFORE)?;
        if before.CompareEndpoints(start, field, start)? < 0 {
            before.MoveEndpointByRange(start, field, start)?;
        }
        let after = selection.Clone()?;
        after.MoveEndpointByRange(start, selection, end)?;
        after.MoveEndpointByUnit(end, TextUnit_Character, MAX_AFTER)?;
        if after.CompareEndpoints(end, field, end)? > 0 {
            after.MoveEndpointByRange(end, field, end)?;
        }
        Ok(Some((
            String::from_utf16_lossy(&before.GetText(MAX_BEFORE)?),
            String::from_utf16_lossy(&after.GetText(MAX_AFTER)?),
        )))
    }
}

/// UI Automation fails with E_FAIL when one thread starts COM while another one tears
/// it down. The app runs one capture at a time; so do the tests.
#[cfg(test)]
pub fn one_at_a_time() -> std::sync::MutexGuard<'static, ()> {
    static TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());
    TURN.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_tokens_only() {
        let text = "Clé : sk-proj-abc123DEF456ghi789 pour Chloé\nà 14 h 30";
        assert_eq!(redact(text), "Clé : … pour Chloé\nà 14 h 30");
        let plain = "anticonstitutionnellement, btp-crm et codenotch-voice v0.1.0 ";
        assert_eq!(redact(plain), plain);
    }

    #[test]
    fn empty_fields_are_not_sent() {
        let ctx = AppContext { app: "slack.exe".into(), ..Default::default() };
        assert_eq!(serde_json::to_string(&ctx).unwrap(), r#"{"app":"slack.exe"}"#);
    }

    #[test]
    fn settings_gate_the_capture() {
        let config = Config::default();
        assert!(is_excluded("KeePassXC.exe", &config.context_exclude));
        assert!(is_excluded("windowsterminal.exe", &config.context_exclude));
        assert!(!is_excluded("slack.exe", &config.context_exclude));
        assert!(begin(&Config { context_app: false, ..config }).finish().is_none());
    }

    /// Reads real Win32 edit controls through UI Automation, without taking focus.
    mod edit_control {
        use std::sync::mpsc;

        use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
        use windows::Win32::System::Threading::GetCurrentThreadId;
        use windows::Win32::UI::WindowsAndMessaging::*;
        use windows::core::HSTRING;

        use super::super::{Com, MAX_BEFORE, around_caret, automation, one_at_a_time};

        const EM_SETSEL: u32 = 0x00B1;
        const PASSWORD: u32 = 0x0020;

        fn read(text: &str, style: u32, sel: (usize, isize)) -> Option<(String, String)> {
            let _turn = one_at_a_time();
            let (class, text) = (HSTRING::from("EDIT"), HSTRING::from(text));
            let (tx, rx) = mpsc::channel();
            let owner = std::thread::spawn(move || unsafe {
                let hwnd = CreateWindowExW(
                    WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                    &class,
                    &text,
                    WS_POPUP | WINDOW_STYLE(style),
                    0,
                    0,
                    300,
                    40,
                    None,
                    None,
                    None,
                    None,
                )
                .unwrap();
                SendMessageW(hwnd, EM_SETSEL, Some(WPARAM(sel.0)), Some(LPARAM(sel.1)));
                tx.send((hwnd.0 as isize, GetCurrentThreadId())).unwrap();
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                    DispatchMessageW(&msg);
                }
                let _ = DestroyWindow(hwnd);
            });
            let (hwnd, thread) = rx.recv().unwrap();
            let out = {
                let _com = Com::init().unwrap();
                let hwnd = HWND(hwnd as *mut _);
                let element = unsafe { automation().unwrap().ElementFromHandle(hwnd) }.unwrap();
                around_caret(&element).unwrap()
            };
            unsafe { PostThreadMessageW(thread, WM_QUIT, WPARAM(0), LPARAM(0)) }.unwrap();
            owner.join().unwrap();
            out
        }

        #[test]
        fn splits_at_the_caret_and_drops_the_selection() {
            let (before, after) = read("Merci Chloé pour hier", 0, (11, 11)).unwrap();
            assert_eq!((before.as_str(), after.as_str()), ("Merci Chloé", " pour hier"));
            let (before, after) = read("Merci Chloé pour hier", 0, (6, 11)).unwrap();
            assert_eq!((before.as_str(), after.as_str()), ("Merci ", " pour hier"));
        }

        #[test]
        fn long_text_is_cut_near_the_caret() {
            let text = format!("{}FIN", "a ".repeat(3000));
            let end = text.len();
            let (before, after) = read(&text, 0, (end, end as isize)).unwrap();
            assert_eq!(before.chars().count(), MAX_BEFORE as usize);
            assert!(before.ends_with("FIN"));
            assert_eq!(after, "");
        }

        #[test]
        fn password_fields_are_never_read() {
            assert!(read("hunter2", PASSWORD, (0, 0)).is_none());
        }
    }
}
