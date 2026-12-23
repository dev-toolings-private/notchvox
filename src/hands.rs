//! Prototype. What a spoken order sees and touches: the controls of a window, as
//! Windows describes them to screen readers, and the few things done with them.
//!
//! A control is worked through UI Automation when it allows it, which most do: the mouse
//! does not move and the app may even be behind another one. What Windows does not
//! describe is found in the picture of the window (`sight.rs`), and clicked.
//!
//! Everything here belongs to one thread, which holds the `Eyes`.

use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, KF_FLAG_DEFAULT, SHGetKnownFolderItem,
    SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GA_ROOT, GW_OWNER, GWL_EXSTYLE, GetAncestor, GetClassNameW, GetCursorPos, GetForegroundWindow,
    GetWindow, GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW, GetWindowThreadProcessId, IsWindowVisible,
    SW_SHOWNORMAL, SetCursorPos, WS_EX_TOOLWINDOW, WindowFromPoint,
};
use windows::core::{BOOL, HSTRING, PCWSTR};

use crate::config::Config;
use crate::context::{self, Com};
use crate::win::Hwnd;
use crate::place::{self, Place};
use crate::sight::{self, Mark, Picture};
use crate::{paste, t, voice};

/// What can be worked, and how it is called for the model that chooses.
const KINDS: [(UIA_CONTROLTYPE_ID, &str); 12] = [
    (UIA_ButtonControlTypeId, "button"),
    (UIA_SplitButtonControlTypeId, "button"),
    (UIA_CheckBoxControlTypeId, "checkbox"),
    (UIA_RadioButtonControlTypeId, "radio"),
    (UIA_ComboBoxControlTypeId, "list"),
    (UIA_EditControlTypeId, "field"),
    (UIA_HyperlinkControlTypeId, "link"),
    (UIA_ListItemControlTypeId, "item"),
    (UIA_DataItemControlTypeId, "item"),
    (UIA_TreeItemControlTypeId, "item"),
    (UIA_MenuItemControlTypeId, "menu"),
    (UIA_TabItemControlTypeId, "tab"),
];

/// A window being looked at: see `Scene::seeing`.
pub type Seeing = thread::JoinHandle<Option<(Picture, Vec<Mark>)>>;
/// What was only seen.
pub const TEXT: &str = "text";
pub const DRAWING: &str = "drawing";

/// A name longer than this is a paragraph somebody made clickable.
const NAME: usize = 80;
/// Fewer controls than this is not a whole window: its own three buttons, no more.
const BARE: usize = 4;
/// Fewer than this, and most of the window is not described.
const FEW: usize = 12;
/// A text up to this long is typed; a longer one is pasted.
const SHORT: usize = 300;
/// An app shows what was typed.
const WRITTEN: Duration = Duration::from_millis(400);
/// The same, for a field that does not tell what it contains.
const UNSEEN: Duration = Duration::from_millis(60);
/// A field takes the keyboard.
const FOCUS: Duration = Duration::from_millis(600);
/// The provider of a control went quiet: usually a dialog it has just opened.
const UIA_E_TIMEOUT: i32 = 0x8013_1505_u32 as i32;

pub struct Control {
    pub kind: &'static str,
    pub name: String,
    pub focused: bool,
    place: RECT,
    /// `None`: it was only seen.
    element: Option<IUIAutomationElement>,
}

impl Control {
    /// Letters typed too early go to whatever had the focus, where each may be a shortcut:
    /// nothing is typed until the field has it.
    fn take_focus(&self) -> anyhow::Result<()> {
        let element = self.element.as_ref().context(t!("order.gone"))?;
        let start = Instant::now();
        // SAFETY: COM calls on an interface owned by this thread.
        unsafe {
            element.SetFocus().context(t!("order.gone"))?;
            let mut asked = start;
            while !element.CurrentHasKeyboardFocus().is_ok_and(|has| has.as_bool()) {
                if start.elapsed() > FOCUS {
                    bail!(t!("order.not_written"));
                }
                // A window that was just brought to the front may have put it back.
                if asked.elapsed() > FOCUS / 4 {
                    asked = Instant::now();
                    let _ = element.SetFocus();
                }
                thread::sleep(Duration::from_millis(5));
            }
        }
        Ok(())
    }

    fn value(&self) -> Option<String> {
        // SAFETY: COM calls on interfaces owned by this thread.
        unsafe {
            let element = self.element.as_ref()?;
            let pattern = element.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId).ok()?;
            Some(String::from_utf16_lossy(&pattern.CurrentValue().ok()?))
        }
    }
}

/// A window at one moment.
pub struct Scene {
    pub window: Hwnd,
    /// `chrome.exe`
    pub app: String,
    /// An app that must not be read (`context_exclude`): `controls` is empty then.
    pub private: bool,
    /// What Windows describes, then what was only seen.
    pub controls: Vec<Control>,
    picture: Option<Picture>,
}

pub struct Eyes {
    uia: IUIAutomation,
    wanted: IUIAutomationCondition,
    cache: IUIAutomationCacheRequest,
    // Last: COM must outlive what it gave.
    _com: Com,
}

impl Eyes {
    pub fn open() -> anyhow::Result<Self> {
        let com = Com::init().context(t!("order.no_eyes"))?;
        // SAFETY: COM calls on interfaces owned by this thread.
        unsafe {
            let uia = context::automation().context(t!("order.no_eyes"))?;
            let is = |property, value: VARIANT| uia.CreatePropertyCondition(property, &value);
            let kinds: Vec<_> = KINDS
                .iter()
                .map(|(kind, _)| is(UIA_ControlTypePropertyId, VARIANT::from(kind.0)).map(Some))
                .collect::<Result<_, _>>()?;
            let wanted = uia.CreateAndConditionFromNativeArray(&[
                Some(is(UIA_IsOffscreenPropertyId, VARIANT::from(false))?),
                Some(is(UIA_IsEnabledPropertyId, VARIANT::from(true))?),
                Some(uia.CreateOrConditionFromNativeArray(&kinds)?),
            ])?;
            // All in one trip: asking each control for its name takes seconds.
            let cache = uia.CreateCacheRequest()?;
            for property in [
                UIA_NamePropertyId,
                UIA_ControlTypePropertyId,
                UIA_BoundingRectanglePropertyId,
                UIA_IsPasswordPropertyId,
                UIA_HasKeyboardFocusPropertyId,
            ] {
                cache.AddProperty(property)?;
            }
            Ok(Self { uia, wanted, cache, _com: com })
        }
    }

    /// The controls in sight of `window`, and of the menus it opened.
    pub fn look(&self, window: Hwnd, exclude: &[String]) -> anyhow::Result<Scene> {
        let process = process_of(window.hwnd());
        let app = context::process_name(process).unwrap_or_default();
        let private = context::is_excluded(&app, exclude);
        let mut scene = Scene { window, private, app, controls: Vec::new(), picture: None };
        if scene.private {
            return Ok(scene);
        }
        self.read(&mut scene, process)?;
        // Some apps only describe themselves once they were asked to.
        if scene.controls.len() < BARE {
            thread::sleep(Duration::from_millis(150));
            scene.controls.clear();
            self.read(&mut scene, process)?;
        }
        Ok(scene)
    }

    fn read(&self, scene: &mut Scene, process: u32) -> anyhow::Result<()> {
        let window = scene.window;
        for root in menus_of(window.hwnd(), process).into_iter().chain([window.hwnd()]) {
            // SAFETY: as above; a window that has just closed gives an error.
            let found = unsafe {
                let Ok(root) = self.uia.ElementFromHandle(root) else { continue };
                root.FindAllBuildCache(TreeScope_Descendants, &self.wanted, &self.cache)
                    .context(t!("order.no_eyes"))?
            };
            for at in 0..unsafe { found.Length() }.unwrap_or(0) {
                if let Some(control) = unsafe { found.GetElement(at) }.ok().and_then(control) {
                    scene.controls.push(control);
                }
            }
        }
        Ok(())
    }
}

fn control(element: IUIAutomationElement) -> Option<Control> {
    // SAFETY: reads what `FindAllBuildCache` already brought.
    unsafe {
        // Not even its name: nothing may be typed there.
        if element.CachedIsPassword().is_ok_and(|p| p.as_bool()) {
            return None;
        }
        let its = element.CachedControlType().ok()?;
        let kind = KINDS.iter().find(|(id, _)| *id == its)?.1;
        let name = String::from_utf16_lossy(&element.CachedName().unwrap_or_default());
        let name: String = name.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(NAME).collect();
        let place = element.CachedBoundingRectangle().ok()?;
        let flat = place.right <= place.left || place.bottom <= place.top;
        if flat || (name.is_empty() && kind != "field") {
            return None;
        }
        let focused = element.CachedHasKeyboardFocus().is_ok_and(|f| f.as_bool());
        Some(Control { kind, name, focused, place, element: Some(element) })
    }
}

fn process_of(window: HWND) -> u32 {
    let mut process = 0;
    // SAFETY: accepts any window, even one that has just closed.
    unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
    process
}

/// Menus and small panels are windows of their own.
fn menus_of(window: HWND, process: u32) -> Vec<HWND> {
    all_windows()
        .into_iter()
        .filter(|other| {
            // SAFETY: plain questions about a window.
            let owned = unsafe { GetWindow(*other, GW_OWNER) }.is_ok_and(|owner| owner == window);
            *other != window && process_of(*other) == process && (owned || class(*other) == "#32768")
        })
        .collect()
}

fn class(window: HWND) -> String {
    let mut name = [0u16; 64];
    // SAFETY: the buffer outlives the call.
    let length = unsafe { GetClassNameW(window, &mut name) }.max(0) as usize;
    String::from_utf16_lossy(&name[..length])
}

/// The windows in sight, the front one first.
fn all_windows() -> Vec<HWND> {
    unsafe extern "system" fn each(window: HWND, list: LPARAM) -> BOOL {
        // SAFETY: `list` is the vector below, alive for the whole enumeration.
        unsafe {
            if IsWindowVisible(window).as_bool() {
                (*(list.0 as *mut Vec<HWND>)).push(window);
            }
        }
        true.into()
    }
    let mut list: Vec<HWND> = Vec::new();
    // SAFETY: `each` only runs during the call.
    let _ = unsafe { EnumWindows(Some(each), LPARAM(&raw mut list as isize)) };
    list
}

/// A window by its class and the start of its title.
#[cfg(test)]
pub fn find(its_class: &str, its_title: &str) -> Option<Hwnd> {
    let mut all = all_windows().into_iter().filter(|w| class(*w) == its_class).map(Hwnd::from_raw);
    all.find(|w| title(*w).starts_with(its_title))
}

#[cfg(test)]
pub fn title(window: Hwnd) -> String {
    let mut title = [0u16; 256];
    // SAFETY: the buffer outlives the call.
    let length = unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowTextW(window.hwnd(), &mut title) };
    String::from_utf16_lossy(&title[..length.max(0) as usize])
}

#[cfg(test)]
impl Hwnd {
    /// Not in the taskbar.
    pub fn is_shown(self) -> bool {
        // SAFETY: a plain question about a window.
        !unsafe { windows::Win32::UI::WindowsAndMessaging::IsIconic(self.hwnd()) }.as_bool()
    }
}

/// A window the user could go to.
#[derive(Clone, Debug)]
pub struct Open {
    pub window: Hwnd,
    pub app: String,
}

pub fn open_windows() -> Vec<Open> {
    let its = |window: HWND| {
        // SAFETY: plain questions about a window; `hidden` is the size that is asked for.
        unsafe {
            let mut hidden = 0u32;
            let _ = DwmGetWindowAttribute(window, DWMWA_CLOAKED, (&raw mut hidden).cast(), 4);
            let tool = GetWindowLongPtrW(window, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0;
            let titled = GetWindowTextLengthW(window) > 0;
            if hidden != 0 || tool || !titled || process_of(window) == std::process::id() {
                return None;
            }
            // The desktop is an « explorer » too, but not a window to go to.
            let files = || (class(window) == "CabinetWClass").then(|| t!("order.files").to_string());
            let app = Hwnd::from_raw(window).app_name().or_else(files)?;
            Some(Open { window: Hwnd::from_raw(window), app })
        }
    };
    all_windows().into_iter().filter_map(its).collect()
}

/// An app of the Start menu.
#[derive(Clone, Debug, PartialEq)]
pub struct App {
    pub name: String,
    id: String,
}

impl App {
    #[cfg(test)]
    pub fn named(name: &str) -> Self {
        Self { name: name.into(), id: String::new() }
    }
}

static APPS: Mutex<Vec<App>> = Mutex::new(Vec::new());

/// Lists the apps, about half a second: ahead of the first order, on its own thread.
pub fn find_apps() {
    let Some(_com) = Com::init() else { return };
    let list = || -> windows::core::Result<Vec<App>> {
        // SAFETY: COM calls on interfaces owned by this thread; each name is freed once.
        unsafe {
            let text = |item: &IShellItem, form| {
                let name = item.GetDisplayName(form)?;
                let text = String::from_utf16_lossy(name.as_wide());
                CoTaskMemFree(Some(name.0 as _));
                Ok::<_, windows::core::Error>(text)
            };
            let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)?;
            let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
            let mut apps = Vec::new();
            loop {
                let mut next = [None];
                let _ = items.Next(&mut next, None);
                let [Some(item)] = next else { break };
                if let (Ok(name), Ok(id)) = (text(&item, SIGDN_NORMALDISPLAY), text(&item, SIGDN_PARENTRELATIVEPARSING))
                {
                    apps.push(App { name, id });
                }
            }
            Ok(apps)
        }
    };
    if let Ok(apps) = list() {
        *APPS.lock().unwrap() = apps;
    }
}

pub fn apps() -> Vec<App> {
    APPS.lock().unwrap().clone()
}

/// Starts an app of that list, and nothing else: no path, no argument.
pub fn launch(app: &App) -> anyhow::Result<()> {
    let target = HSTRING::from(format!("shell:AppsFolder\\{}", app.id));
    // SAFETY: the text outlives the call.
    let done = unsafe { ShellExecuteW(None, PCWSTR::null(), &target, PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
    // Below 33 it is an error, says the documentation.
    if done.0 as usize <= 32 {
        bail!(t!("order.not_started", name = app.name));
    }
    Ok(())
}

/// Brings a window to the front, and says whether Windows agreed.
pub fn show(window: Hwnd) -> anyhow::Result<()> {
    if window.in_front() {
        return Ok(());
    }
    // Windows lets the program that made the last input choose the front window. This key
    // is assigned to nothing.
    let _ = send(&[key(VIRTUAL_KEY(0xE8), KEYEVENTF_KEYUP)]);
    window.bring_to_front();
    let start = Instant::now();
    while !window.in_front() {
        if start.elapsed() > Duration::from_millis(400) {
            bail!(t!("order.not_in_front"));
        }
        thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

impl Scene {
    /// Looks at the window itself, for the texts and the drawings that Windows does not
    /// describe. It stays on this PC. In a large window that takes half a second: names do
    /// not wait for it.
    pub fn seeing(&self) -> Option<Seeing> {
        if self.private || self.picture.is_some() {
            return None;
        }
        let window = self.window;
        let known: Vec<_> = self.controls.iter().map(|c| (c.place, c.name.clone())).collect();
        Some(thread::spawn(move || {
            let picture = Picture::of(window.hwnd())?;
            let marks = picture.marks(&known);
            Some((picture, marks))
        }))
    }

    /// Adds what was found, after what Windows describes: numbers stay right.
    pub fn saw(&mut self, seeing: Seeing) {
        let Some((picture, marks)) = seeing.join().ok().flatten() else { return };
        self.controls.extend(marks.into_iter().map(|mark| Control {
            kind: if mark.text.is_empty() { DRAWING } else { TEXT },
            place: picture.on_screen(&mark.place),
            name: mark.text,
            focused: false,
            element: None,
        }));
        self.picture = Some(picture);
    }

    /// Both, at once.
    pub fn see(&mut self) {
        if let Some(seeing) = self.seeing() {
            self.saw(seeing);
        }
    }

    /// Does Windows describe so little of it that names cannot be enough?
    pub fn is_bare(&self) -> bool {
        self.controls.iter().filter(|control| control.element.is_some()).count() < FEW
    }

    /// The drawings, with their numbers, as a picture to send. The texts are not in it.
    pub fn board(&self) -> Option<Vec<u8>> {
        let picture = self.picture.as_ref()?;
        let all = self.controls.iter().enumerate().filter(|(_, control)| control.kind == DRAWING);
        picture.board(&all.map(|(at, control)| (at, picture.in_picture(&control.place))).collect::<Vec<_>>())
    }

    /// Where the middle of a control is, from the corner of the window.
    pub fn whereabouts(&self, control: &Control) -> (i32, i32) {
        let place = self.picture.as_ref().map_or(control.place, |picture| picture.in_picture(&control.place));
        let POINT { x, y } = sight::middle(&place);
        (x, y)
    }

    /// Works a control. With `only_select`, it is chosen but not opened, like one click on
    /// a file.
    pub fn click(&self, at: usize, only_select: bool) -> anyhow::Result<()> {
        let control = self.controls.get(at).context(t!("order.gone"))?;
        let Some(element) = &control.element else { return self.click_what_was_seen(control) };
        // SAFETY: COM calls on interfaces owned by this thread.
        let done = unsafe {
            let select = || {
                let pattern =
                    element.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId);
                pattern.ok().map(|p| p.Select())
            };
            let invoke = || {
                let pattern = element.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId);
                pattern.ok().map(|p| p.Invoke())
            };
            let unfold = || {
                let pattern =
                    element.GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(UIA_ExpandCollapsePatternId);
                pattern.ok().map(|p| {
                    let open = p.CurrentExpandCollapseState() == Ok(ExpandCollapseState_Expanded);
                    if open { p.Collapse() } else { p.Expand() }
                })
            };
            let toggle = || {
                let pattern = element.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId);
                pattern.ok().map(|p| p.Toggle())
            };
            if control.kind == "field" {
                Some(element.SetFocus())
            } else if only_select {
                select().or_else(invoke)
            } else {
                invoke().or_else(select).or_else(unfold).or_else(toggle)
            }
        };
        match done {
            Some(Ok(())) => Ok(()),
            // Done, but it opened something that keeps it busy.
            Some(Err(err)) if err.code().0 == UIA_E_TIMEOUT => Ok(()),
            _ => self.click_with_the_mouse(control),
        }
    }

    /// The page may have moved since: something else would be under the mouse.
    fn click_what_was_seen(&self, control: &Control) -> anyhow::Result<()> {
        show(self.window)?;
        let (before, now) = (self.picture.as_ref(), Picture::of(self.window.hwnd()));
        let same = before.zip(now).is_some_and(|(before, now)| {
            before.still_shows(&now, &before.in_picture(&control.place))
        });
        if !same {
            bail!(t!("order.moved"));
        }
        self.click_with_the_mouse(control)
    }

    /// For the few that only know the mouse. It goes back where it was.
    fn click_with_the_mouse(&self, control: &Control) -> anyhow::Result<()> {
        show(self.window)?;
        self.at_that_point(sight::middle(&control.place), &[MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP], 0)
    }

    pub fn scroll(&self, down: bool) -> anyhow::Result<()> {
        const NOTCHES: i32 = 5;
        let mut place = RECT::default();
        // SAFETY: `place` outlives the call.
        unsafe { GetWindowRect(self.window.hwnd(), &mut place) }?;
        show(self.window)?;
        let turn = if down { -120 * NOTCHES } else { 120 * NOTCHES };
        // The wheel goes to what is under the mouse.
        let mut mouse = POINT::default();
        // SAFETY: as above.
        unsafe { GetCursorPos(&mut mouse) }?;
        let inside =
            (place.left..place.right).contains(&mouse.x) && (place.top..place.bottom).contains(&mouse.y);
        let at = if inside {
            mouse
        } else {
            POINT { x: (place.left + place.right) / 2, y: (place.top + place.bottom) / 2 }
        };
        self.at_that_point(at, &[MOUSEEVENTF_WHEEL], turn)
    }

    fn at_that_point(&self, at: POINT, events: &[MOUSE_EVENT_FLAGS], data: i32) -> anyhow::Result<()> {
        let mut before = POINT::default();
        // SAFETY: plain calls; the point is checked to belong to that program, so that a
        // window that came in between gets nothing.
        unsafe {
            if process_of(GetAncestor(WindowFromPoint(at), GA_ROOT)) != process_of(self.window.hwnd()) {
                bail!(t!("order.hidden"));
            }
            GetCursorPos(&mut before)?;
            SetCursorPos(at.x, at.y)?;
        }
        let events: Vec<INPUT> = events
            .iter()
            .map(|flags| INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 { mi: MOUSEINPUT { dwFlags: *flags, mouseData: data as u32, ..Default::default() } },
            })
            .collect();
        let sent = send(&events);
        thread::sleep(Duration::from_millis(20));
        // SAFETY: as above.
        let _ = unsafe { SetCursorPos(before.x, before.y) };
        sent
    }

    /// Writes where the user is, or in that field. `true` in a bare terminal.
    pub fn write(&self, into: Option<usize>, text: &str, config: &Config) -> anyhow::Result<bool> {
        self.take_the_keyboard()?;
        let field = into.map(|at| self.controls.get(at).context(t!("order.gone"))).transpose()?;
        match field {
            Some(field) if field.element.is_none() => {
                self.click_what_was_seen(field)?;
                // Nothing tells when it has the cursor.
                thread::sleep(UNSEEN);
            }
            Some(field) => field.take_focus()?,
            None => {}
        }
        // A short line needs no clipboard, which takes half a second to give back.
        if text.contains(['\n', '\r']) || text.chars().count() > SHORT {
            return voice::type_in(text, config);
        }
        let shell = place::in_front(false) == Place::Shell;
        let before = field.and_then(Control::value);
        type_keys(text)?;
        // The letters are only on their way: an act that moves the focus now would send the
        // last ones elsewhere. What the field contains is compared here, and goes nowhere.
        let start = Instant::now();
        match (field, before) {
            (Some(field), Some(before)) => {
                while !field.value().is_some_and(|value| value != before && value.contains(text)) {
                    if start.elapsed() > WRITTEN {
                        // Some fields write it their own way, with a capital for instance.
                        let changed = field.value().is_none_or(|value| value != before);
                        return if changed { Ok(shell) } else { bail!(t!("order.not_written")) };
                    }
                    thread::sleep(Duration::from_millis(10));
                }
            }
            _ => thread::sleep(UNSEEN),
        }
        Ok(shell)
    }

    /// Through the address bar.
    pub fn search(&self, text: &str) -> anyhow::Result<()> {
        self.press("ctrl+l")?;
        thread::sleep(Duration::from_millis(60));
        type_keys(&text.split_whitespace().collect::<Vec<_>>().join(" "))?;
        // The browser may have completed the address with an older one: that part goes.
        send(&[key(VK_DELETE, KEYBD_EVENT_FLAGS(0)), key(VK_DELETE, KEYEVENTF_KEYUP)])?;
        send(&[key(VK_RETURN, KEYBD_EVENT_FLAGS(0)), key(VK_RETURN, KEYEVENTF_KEYUP)])
    }

    pub fn press(&self, keys: &str) -> anyhow::Result<()> {
        let keys = chord(keys).context(t!("order.gone"))?;
        self.take_the_keyboard()?;
        paste::wait_for_free_modifiers();
        let down = keys.iter().map(|k| key(*k, KEYBD_EVENT_FLAGS(0)));
        let up = keys.iter().rev().map(|k| key(*k, KEYEVENTF_KEYUP));
        send(&down.chain(up).collect::<Vec<_>>())
    }

    /// What is typed goes to the front window: it must still be this one, or a menu of it.
    fn take_the_keyboard(&self) -> anyhow::Result<()> {
        // SAFETY: a plain question.
        let front = unsafe { GetForegroundWindow() };
        if process_of(front) == process_of(self.window.hwnd()) {
            return Ok(());
        }
        show(self.window)
    }
}

/// The keys an order may press. Nothing else can be: a model chooses among them.
pub const KEYS: [&str; 27] = [
    "enter", "tab", "backspace", "delete", "up", "down", "left", "right", "pageup", "pagedown", "ctrl+home", "ctrl+end",
    "ctrl+a", "ctrl+c", "ctrl+x", "ctrl+z", "ctrl+y", "ctrl+s", "ctrl+f", "ctrl+t", "ctrl+w", "ctrl+l",
    "ctrl+tab", "ctrl+shift+tab", "ctrl+shift+t", "alt+left", "alt+right",
];
/// Said, never chosen by a model.
const SAID: [&str; 7] = ["ctrl+v", "f5", "alt+f4", "win+up", "win+down", "volumeup", "volumedown"];

fn chord(keys: &str) -> Option<Vec<VIRTUAL_KEY>> {
    let one = |name: &str| {
        Some(match name {
            "ctrl" => VK_CONTROL,
            "shift" => VK_SHIFT,
            "alt" => VK_MENU,
            "win" => VK_LWIN,
            "enter" => VK_RETURN,
            "tab" => VK_TAB,
            "backspace" => VK_BACK,
            "delete" => VK_DELETE,
            "up" => VK_UP,
            "down" => VK_DOWN,
            "left" => VK_LEFT,
            "right" => VK_RIGHT,
            "pageup" => VK_PRIOR,
            "pagedown" => VK_NEXT,
            "home" => VK_HOME,
            "end" => VK_END,
            "f4" => VK_F4,
            "f5" => VK_F5,
            "volumeup" => VK_VOLUME_UP,
            "volumedown" => VK_VOLUME_DOWN,
            letter if letter.len() == 1 => VIRTUAL_KEY(u16::from(letter.as_bytes()[0].to_ascii_uppercase())),
            _ => return None,
        })
    };
    if !KEYS.contains(&keys) && !SAID.contains(&keys) {
        return None;
    }
    keys.split('+').map(one).collect()
}

fn key(key: VIRTUAL_KEY, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    // Without it, they are the ones of the numeric pad.
    let apart = [
        VK_UP, VK_DOWN, VK_LEFT, VK_RIGHT, VK_PRIOR, VK_NEXT, VK_HOME, VK_END, VK_DELETE, VK_LWIN, VK_VOLUME_UP,
        VK_VOLUME_DOWN,
    ];
    let flags = if apart.contains(&key) { flags | KEYEVENTF_EXTENDEDKEY } else { flags };
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: key, dwFlags: flags, ..Default::default() } },
    }
}

/// Letter by letter, whatever the keyboard.
fn type_keys(text: &str) -> anyhow::Result<()> {
    paste::wait_for_free_modifiers();
    let unit = |unit: u16, flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wScan: unit, dwFlags: KEYEVENTF_UNICODE | flags, ..Default::default() },
        },
    };
    let text = text.encode_utf16().filter(|unit| *unit >= 32);
    let inputs: Vec<INPUT> =
        text.flat_map(|u| [unit(u, KEYBD_EVENT_FLAGS(0)), unit(u, KEYEVENTF_KEYUP)]).collect();
    send(&inputs)
}

fn send(inputs: &[INPUT]) -> anyhow::Result<()> {
    // SAFETY: plain structures, copied by Windows.
    let sent = unsafe { SendInput(inputs, size_of::<INPUT>() as i32) };
    if sent as usize != inputs.len() {
        bail!(t!("paste.refused"));
    }
    Ok(())
}

pub fn mouse() -> (i32, i32) {
    let mut at = POINT::default();
    // SAFETY: `at` outlives the call.
    let _ = unsafe { GetCursorPos(&mut at) };
    (at.x, at.y)
}

#[cfg(test)]
pub mod tests {
    use std::sync::mpsc;

    use windows::Win32::Foundation::{LRESULT, WPARAM};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::*;

    use super::*;

    /// The field of a window that was behind another one, eight times in a row.
    #[test]
    #[ignore = "acts on the windows of scripts/order-bench.ps1"]
    fn writes_after_a_switch_for_real() {
        let _turn = context::one_at_a_time();
        let folder = find("CabinetWClass", "Notchvox-essai").unwrap();
        let page = find("Chrome_WidgetWin_1", "Notchvox-essai").unwrap();
        let eyes = Eyes::open().unwrap();
        // The page may still hold what an earlier run wrote.
        let word = |n: usize| format!("essai{}-{n}", std::process::id());
        for n in 0..8 {
            show(folder).unwrap();
            thread::sleep(Duration::from_millis(150));
            let scene = eyes.look(page, &[]).unwrap();
            let name = if n % 2 == 0 { "Titre" } else { "Message" };
            let field = scene.controls.iter().position(|c| c.kind == "field" && c.name == name).unwrap();
            let start = Instant::now();
            scene.write(Some(field), &word(n), &Config::default()).unwrap();
            println!("written in {} ms", start.elapsed().as_millis());
            assert!(scene.controls[field].value().unwrap().contains(&word(n)));
        }
        // The other field did not get any of it. The page says so in its title, a little later.
        let start = Instant::now();
        while !title(page).contains(&word(7)) && start.elapsed() < Duration::from_secs(1) {
            thread::sleep(Duration::from_millis(20));
        }
        let title = title(page);
        assert!((0..8).all(|n| title.matches(&word(n)).count() == 1), "{title}");
    }

    /// Two orders close to each other, or an order while the app reads another window.
    #[test]
    fn eyes_open_side_by_side() {
        let failed: Vec<String> = thread::scope(|scope| {
            let open = |_| (0..20).filter_map(|n| Some(format!("{n}: {:#}", Eyes::open().err()?))).collect::<Vec<_>>();
            let lanes: Vec<_> = (0..4).map(|lane| scope.spawn(move || open(lane))).collect();
            lanes.into_iter().flat_map(|lane| lane.join().unwrap()).collect()
        });
        assert!(failed.is_empty(), "{failed:?}");
    }

    #[test]
    fn only_known_keys_are_pressed() {
        for keys in KEYS.iter().chain(&SAID) {
            assert!(chord(keys).is_some(), "{keys}");
        }
        assert_eq!(chord("ctrl+shift+t").unwrap(), [VK_CONTROL, VK_SHIFT, VK_T]);
        for keys in ["win+r", "ctrl+alt+delete", "alt+f4 ", "", "a"] {
            assert!(chord(keys).is_none(), "{keys}");
        }
    }

    static CLICKS: Mutex<Vec<usize>> = Mutex::new(Vec::new());

    /// A real window with real controls, that never takes the focus: a class, a text and a
    /// style each, one under the other. Their numbers start at 7.
    pub fn with_window(controls: &'static [(&str, &str, u32)], run: impl FnOnce(Hwnd)) {
        unsafe extern "system" fn hear(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
            // The fields send some too, with a code: a click has none.
            if message == WM_COMMAND && w.0 >> 16 == 0 {
                CLICKS.lock().unwrap().push(w.0 & 0xffff);
            }
            // SAFETY: hands over what it received.
            unsafe { DefWindowProcW(window, message, w, l) }
        }
        let (tx, rx) = mpsc::channel();
        let owner = thread::spawn(move || unsafe {
            let class = HSTRING::from("notchvox-hands-test");
            let description =
                WNDCLASSW { lpfnWndProc: Some(hear), lpszClassName: PCWSTR(class.as_ptr()), ..Default::default() };
            RegisterClassW(&description);
            let make = |class: &str, text: &str, style: WINDOW_STYLE, y: i32, parent: Option<HWND>, id: isize| {
                let (class, text) = (HSTRING::from(class), HSTRING::from(text));
                let id = parent.map(|_| HMENU(id as *mut _));
                CreateWindowExW(WS_EX_NOACTIVATE, &class, &text, style, 0, y, 200, 30, parent, id, None, None).unwrap()
            };
            let window = make("notchvox-hands-test", "Essai", WS_POPUP | WS_VISIBLE, 0, None, 0);
            let height = 40 * controls.len() as i32 + 40;
            let _ = SetWindowPos(window, None, 0, 0, 220, height, SWP_NOMOVE | SWP_NOACTIVATE);
            for (at, (class, text, style)) in controls.iter().enumerate() {
                let style = WS_CHILD | WS_VISIBLE | WINDOW_STYLE(*style);
                make(class, text, style, at as i32 * 40, Some(window), at as isize + 7);
            }
            tx.send((window.0 as isize, GetCurrentThreadId())).unwrap();
            let mut message = MSG::default();
            while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                DispatchMessageW(&message);
            }
            let _ = DestroyWindow(window);
        });
        let (window, thread) = rx.recv().unwrap();
        run(Hwnd::from_raw(HWND(window as *mut _)));
        unsafe { PostThreadMessageW(thread, WM_QUIT, WPARAM(0), LPARAM(0)) }.unwrap();
        owner.join().unwrap();
    }

    #[test]
    fn sees_the_controls_and_works_them() {
        with_window(
            &[
                ("BUTTON", "Enregistrer", 0),
                ("BUTTON", "Grisé", WS_DISABLED.0),
                ("EDIT", "bonjour", 0),
                // A password.
                ("EDIT", "hunter2", 0x20),
            ],
            |window| {
                {
                    let _turn = context::one_at_a_time();
                    let eyes = Eyes::open().unwrap();
                    let scene = eyes.look(window, &[]).unwrap();
                    let seen: Vec<_> = scene.controls.iter().map(|c| (c.kind, c.name.as_str())).collect();
                    // Neither the greyed one nor the password.
                    let buttons: Vec<_> = seen.iter().filter(|(kind, _)| *kind == "button").collect();
                    assert_eq!(buttons, [&("button", "Enregistrer")]);
                    assert_eq!(seen.iter().filter(|(kind, _)| *kind == "field").count(), 1, "{seen:?}");
                    let button = scene.controls.iter().position(|c| c.name == "Enregistrer").unwrap();
                    scene.click(button, false).unwrap();
                    // An app that must not be read is not, nor seen.
                    let mut scene = eyes.look(window, std::slice::from_ref(&scene.app)).unwrap();
                    scene.see();
                    assert!(scene.private && scene.controls.is_empty() && scene.board().is_none());
                }
                let start = Instant::now();
                while CLICKS.lock().unwrap().is_empty() && start.elapsed() < Duration::from_secs(2) {
                    thread::sleep(Duration::from_millis(10));
                }
                assert_eq!(*CLICKS.lock().unwrap(), [7]);
            },
        );
    }
}
