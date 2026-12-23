//! Win32 helpers. GPUI can resize a window but not move it, so the island
//! sizes and drags itself with the Win32 API.
//!
//! The island grows and shrinks around an anchor: the bottom centre of the
//! window. It starts above the taskbar, in the middle of the screen; once the
//! user drags it somewhere else, it stays there.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui_kit::{Background, WindowBackgroundAppearance, linear_color_stop, linear_gradient, rgba};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::{CloseHandle, HWND, POINT, RECT};
use windows::Win32::Graphics::Dwm::{
    DWM_WINDOW_CORNER_PREFERENCE, DWMNCRENDERINGPOLICY, DWMNCRP_DISABLED, DWMSBT_TRANSIENTWINDOW, DWMWA_BORDER_COLOR,
    DWMWA_COLOR_NONE, DWMWA_NCRENDERING_POLICY, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, CreateRectRgn, GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL,
    MONITORINFO, MonitorFromPoint, MonitorFromWindow, SetWindowRgn,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON, VK_RBUTTON};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GetClassNameW, GetClientRect, GetCursorPos, GetForegroundWindow, GetSystemMetrics, GetWindowLongPtrW,
    GetWindowRect, GetWindowThreadProcessId, HWND_NOTOPMOST, HWND_TOPMOST, IsIconic, IsWindow, IsZoomed, SM_SWAPBUTTON,
    SPI_GETCLIENTAREAANIMATION, SW_RESTORE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW,
    SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    SystemParametersInfoW, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
};

use crate::places;

static DRAGGING: AtomicBool = AtomicBool::new(false);
/// Space between the island and the taskbar at startup, in logical pixels.
const BOTTOM_MARGIN: f32 = 14.0;

/// Windows 11 22H2 and later draw the blur themselves, with `Hwnd::acrylic`. The older
/// way vanishes while a window is being maximized.
pub fn has_system_backdrop() -> bool {
    windows_version::OsVersion::current().build >= 22621
}

/// « Effets d'animation », in the accessibility settings of Windows.
pub fn animates() -> bool {
    let mut on = windows_core::BOOL(1);
    // SAFETY: a BOOL is what this setting writes, and `on` outlives the call.
    let asked = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut on).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    asked.is_err() || on.as_bool()
}

/// What an ordinary window opens on: see-through. Where Windows can, the kind of blur is
/// chosen once it is open, by `Hwnd::dress`.
pub fn background() -> WindowBackgroundAppearance {
    if has_system_backdrop() { WindowBackgroundAppearance::MicaBackdrop } else { WindowBackgroundAppearance::Blurred }
}

/// The smoked glass of every window, over the desktop that Windows blurs. One piece from
/// edge to edge, lighter at the top.
pub fn smoked_glass() -> Background {
    linear_gradient(180., linear_color_stop(rgba(0x2a2831e8), 0.), linear_color_stop(rgba(0x18171ef0), 1.))
}

/// An edge of the screen the bar is welded to. Away from the taskbar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Edge {
    Top,
    Bottom,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hwnd {
    raw: isize,
}

impl Hwnd {
    pub fn from_window(window: &impl HasWindowHandle) -> Option<Self> {
        match window.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(h) => Some(Self { raw: h.hwnd.get() }),
            _ => None,
        }
    }

    pub fn from_raw(window: HWND) -> Self {
        Self { raw: window.0 as isize }
    }

    #[cfg(test)]
    pub fn numbered(raw: isize) -> Self {
        Self { raw }
    }

    pub fn hwnd(self) -> HWND {
        HWND(self.raw as *mut _)
    }

    /// A dark title bar, for an ordinary window.
    pub fn dark_title_bar(self) {
        let dark = 1i32;
        unsafe {
            let _ = DwmSetWindowAttribute(
                self.hwnd(),
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                (&raw const dark).cast(),
                size_of::<i32>() as u32,
            );
        }
    }

    /// Blurs the desktop behind an ordinary window, opened with `MicaBackdrop`. Windows
    /// draws this blur as a part of the window, so it stays while the window is being
    /// maximized or restored. Only with `has_system_backdrop`.
    pub fn acrylic(self) {
        let kind = DWMSBT_TRANSIENTWINDOW;
        // SAFETY: the value lives through the call, and its size is given.
        unsafe {
            let _ = DwmSetWindowAttribute(
                self.hwnd(),
                DWMWA_SYSTEMBACKDROP_TYPE,
                (&raw const kind).cast(),
                size_of_val(&kind) as u32,
            );
        }
    }

    /// For an ordinary window: dark, and blurred.
    pub fn dress(self) {
        // From another thread: the messages it sends would arrive re-entrantly.
        std::thread::spawn(move || {
            self.dark_title_bar();
            if has_system_backdrop() {
                self.acrylic();
            }
        });
    }

    /// Above the other windows, or among them.
    pub fn keep_on_top(self, on: bool) {
        std::thread::spawn(move || {
            let level = if on { HWND_TOPMOST } else { HWND_NOTOPMOST };
            // SAFETY: changes the order of our own window, nothing else.
            unsafe {
                let _ = SetWindowPos(self.hwnd(), Some(level), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            }
        });
    }

    /// The island has the keyboard: the user is writing to the agent.
    pub fn in_front(self) -> bool {
        unsafe { GetForegroundWindow() == self.hwnd() }
    }

    /// The window in front, when it belongs to another program.
    pub fn of_another_app() -> Option<Self> {
        let mut process = 0;
        // SAFETY: both calls accept any window, even one that has just closed.
        let front = unsafe { GetForegroundWindow() };
        unsafe { GetWindowThreadProcessId(front, Some(&mut process)) };
        (!front.is_invalid() && process != 0 && process != std::process::id()).then_some(Self { raw: front.0 as isize })
    }

    /// Gives it the keyboard. Windows accepts it from the program that has it.
    pub fn bring_to_front(self) {
        // SAFETY: the window may have closed: the calls then fail.
        unsafe {
            if IsIconic(self.hwnd()).as_bool() {
                let _ = ShowWindow(self.hwnd(), SW_RESTORE);
            }
            let _ = SetForegroundWindow(self.hwnd());
        }
    }

    /// It has not been closed since.
    pub fn exists(self) -> bool {
        // SAFETY: accepts anything.
        unsafe { IsWindow(Some(self.hwnd())).as_bool() }
    }

    /// The program it belongs to: « Orca » for `orca.exe`. `None` for a part of
    /// Windows, where nobody writes.
    pub fn app_name(self) -> Option<String> {
        let mut path = [0u16; 1024];
        let mut length = path.len() as u32;
        // SAFETY: `length` is the room in `path`, and the handle is closed once.
        unsafe {
            let mut process = 0;
            GetWindowThreadProcessId(self.hwnd(), Some(&mut process));
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process).ok()?;
            let asked = QueryFullProcessImageNameW(
                process,
                PROCESS_NAME_WIN32,
                windows_core::PWSTR(path.as_mut_ptr()),
                &mut length,
            );
            let _ = CloseHandle(process);
            asked.ok()?;
        }
        app_name(&String::from_utf16_lossy(&path[..length as usize]))
    }

    /// Keeps the island out of the taskbar and Alt+Tab, and removes what
    /// Windows 11 adds around every window (1px border, rounded corners,
    /// shadow): the island draws its own shapes on a see-through window.
    pub fn make_tool_window(self) {
        unsafe {
            let hwnd = self.hwnd();
            let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let style = (style | WS_EX_TOOLWINDOW.0 as isize) & !(WS_EX_APPWINDOW.0 as isize);
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, style);

            let no_border: u32 = DWMWA_COLOR_NONE;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_BORDER_COLOR,
                &no_border as *const _ as *const _,
                size_of::<u32>() as u32,
            );
            let square = DWMWCP_DONOTROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &square as *const _ as *const _,
                size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
            );
            let no_frame = DWMNCRP_DISABLED;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_NCRENDERING_POLICY,
                &no_frame as *const _ as *const _,
                size_of::<DWMNCRENDERINGPOLICY>() as u32,
            );
        }
    }

    pub fn is_dragged() -> bool {
        DRAGGING.load(Ordering::SeqCst)
    }

    /// Makes the window follow the mouse until the left button is released.
    /// Call it on left mouse down.
    ///
    /// It runs on its own thread rather than through Windows' title-bar drag
    /// (`WM_NCLBUTTONDOWN`): that one runs a modal message loop inside the
    /// call, so inside GPUI's mouse handler, and the first timer to fire there
    /// (the input's blinking cursor) panics on the already borrowed `App`.
    ///
    /// With an edge, it only slides along it, from one screen to the next.
    pub fn start_drag(self, edge: Option<Edge>) {
        if DRAGGING.swap(true, Ordering::SeqCst) {
            return;
        }
        std::thread::spawn(move || {
            self.follow_mouse(edge);
            DRAGGING.store(false, Ordering::SeqCst);
        });
    }

    fn follow_mouse(self, edge: Option<Edge>) {
        let hwnd = self.hwnd();
        let (mut grab, mut window) = (POINT::default(), RECT::default());
        unsafe {
            if GetCursorPos(&mut grab).is_err() || GetWindowRect(hwnd, &mut window).is_err() {
                return;
            }
            // Where the mouse holds the island, from its bottom centre, in
            // logical pixels: stays right when a monitor has another scale.
            let scale = self.scale();
            let hold_x = (grab.x - (window.left + window.right) / 2) as f32 / scale;
            let hold_y = (grab.y - window.bottom) as f32 / scale;
            // The physical button that acts as the left one.
            let button = if GetSystemMetrics(SM_SWAPBUTTON) != 0 { VK_RBUTTON } else { VK_LBUTTON };

            let mut last = grab;
            while GetAsyncKeyState(button.0 as i32) < 0 {
                let mut cursor = POINT::default();
                if GetCursorPos(&mut cursor).is_ok() && cursor != last {
                    if GetWindowRect(hwnd, &mut window).is_err() {
                        return;
                    }
                    let scale = self.scale();
                    let x = cursor.x - (hold_x * scale).round() as i32 - (window.right - window.left) / 2;
                    let y = match edge {
                        None => cursor.y - (hold_y * scale).round() as i32 - (window.bottom - window.top),
                        Some(edge) => self.edge_y(Self::work_area_at(cursor), edge, window.bottom - window.top),
                    };
                    if SetWindowPos(hwnd, None, x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE).is_err() {
                        return;
                    }
                    last = cursor;
                }
                std::thread::sleep(Duration::from_millis(4));
            }
            if last != grab {
                let (x, bottom) = self.anchor(false);
                places::change(|places| match edge {
                    None => places.bar = Some((x, bottom)),
                    // Inside its screen, whatever the edge.
                    Some(_) => places.island = Some((x, (window.top + window.bottom) / 2)),
                });
            }
        }
    }

    fn work_area(self) -> RECT {
        // SAFETY: accepts any window.
        Self::work_area_of(unsafe { MonitorFromWindow(self.hwnd(), MONITOR_DEFAULTTONEAREST) })
    }

    fn work_area_at(point: POINT) -> RECT {
        // SAFETY: plain query.
        Self::work_area_of(unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) })
    }

    /// Windows keeps an invisible frame around what is drawn: it goes past the edge.
    fn edge_y(self, work: RECT, edge: Edge, height: i32) -> i32 {
        let (mut window, mut client, mut origin) = (RECT::default(), RECT::default(), POINT::default());
        // SAFETY: plain queries on our own window; on failure the frame counts for nothing.
        unsafe {
            let _ = GetWindowRect(self.hwnd(), &mut window);
            let _ = GetClientRect(self.hwnd(), &mut client);
            let _ = ClientToScreen(self.hwnd(), &mut origin);
        }
        match edge {
            Edge::Top => work.top - (origin.y - window.top),
            Edge::Bottom => work.bottom - height + (window.bottom - origin.y - client.bottom),
        }
    }

    /// Puts the window against that edge, where the user last slid it, else in the
    /// middle of the main screen. Again when a screen or the taskbar has changed: it
    /// only moves when it has to.
    pub fn weld(self, edge: Edge, width: f32, height: f32) {
        let hwnd = self.hwnd();
        // SAFETY: plain queries, then moves of our own window.
        unsafe {
            let kept = places::read()
                .island
                .filter(|(x, y)| !MonitorFromPoint(POINT { x: *x, y: *y }, MONITOR_DEFAULTTONULL).is_invalid());
            let (x, y) = kept.unwrap_or_else(|| {
                let main = Self::work_area_at(POINT { x: 0, y: 0 });
                ((main.left + main.right) / 2, (main.top + main.bottom) / 2)
            });
            let work = Self::work_area_at(POINT { x, y });
            let mut window = RECT::default();
            let place = |scale: f32| {
                let (frame_w, frame_h) = self.frame_size();
                let (w, h) = ((width * scale).round() as i32 + frame_w, (height * scale).round() as i32 + frame_h);
                let left = (x - w / 2).clamp(work.left, (work.right - w).max(work.left));
                let top = self.edge_y(work, edge, h);
                RECT { left, top, right: left + w, bottom: top + h }
            };
            // Twice: arriving on another screen may change the scale.
            for _ in 0..2 {
                let goal = place(self.scale());
                if GetWindowRect(hwnd, &mut window).is_ok() && window == goal {
                    return;
                }
                let (w, h) = (goal.right - goal.left, goal.bottom - goal.top);
                let flags = SWP_NOACTIVATE | SWP_SHOWWINDOW;
                let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), goal.left, goal.top, w, h, flags);
            }
        }
    }

    /// The window in front fills its screen, taskbar included: a film, a game, slides.
    /// Not the desktop, nor a maximized window when the taskbar hides.
    pub fn fills_its_screen(self) -> bool {
        let mut window = RECT::default();
        let mut class = [0u16; 32];
        // SAFETY: plain queries; the window may have closed, and they then fail.
        unsafe {
            let length = GetClassNameW(self.hwnd(), &mut class).max(0) as usize;
            let class = String::from_utf16_lossy(&class[..length]);
            if ["Progman", "WorkerW", "XamlExplorerHostIslandWindow"].contains(&class.as_str())
                || IsZoomed(self.hwnd()).as_bool()
                || IsIconic(self.hwnd()).as_bool()
                || GetWindowRect(self.hwnd(), &mut window).is_err()
            {
                return false;
            }
            let monitor = MonitorFromWindow(self.hwnd(), MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            GetMonitorInfoW(monitor, &mut info).as_bool()
                && window.left <= info.rcMonitor.left
                && window.top <= info.rcMonitor.top
                && window.right >= info.rcMonitor.right
                && window.bottom >= info.rcMonitor.bottom
        }
    }

    pub fn same_screen(self, other: Self) -> bool {
        // SAFETY: accepts any window.
        unsafe {
            MonitorFromWindow(self.hwnd(), MONITOR_DEFAULTTONEAREST)
                == MonitorFromWindow(other.hwnd(), MONITOR_DEFAULTTONEAREST)
        }
    }

    fn work_area_of(monitor: HMONITOR) -> RECT {
        unsafe {
            let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            if GetMonitorInfoW(monitor, &mut info).as_bool() {
                info.rcWork
            } else {
                RECT { left: 0, top: 0, right: 1920, bottom: 1080 }
            }
        }
    }

    /// Physical pixels per logical pixel on the window's current monitor.
    pub fn scale(self) -> f32 {
        unsafe { GetDpiForWindow(self.hwnd()).max(96) as f32 / 96.0 }
    }

    /// The point the island grows around, in physical pixels: its current
    /// bottom centre (wherever the user dragged it), or with `initial`, where the
    /// user last left it, else just above the taskbar in the middle of the screen.
    pub fn anchor(self, initial: bool) -> (i32, i32) {
        unsafe {
            let mut current = RECT::default();
            if !initial && GetWindowRect(self.hwnd(), &mut current).is_ok() {
                return ((current.left + current.right) / 2, current.bottom);
            }
        }
        // Unless its screen is no longer there.
        if let Some((x, y)) = places::read().bar {
            // SAFETY: plain queries and a move of our own window.
            unsafe {
                let on_screen = !MonitorFromPoint(POINT { x, y: y - 1 }, MONITOR_DEFAULTTONULL).is_invalid();
                let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
                // Go there first: `place` measures with the screen the window is on.
                if on_screen && SetWindowPos(self.hwnd(), None, x, y - 1, 0, 0, flags).is_ok() {
                    return (x, y);
                }
            }
        }
        self.bottom_centre()
    }

    /// Just above the taskbar, in the middle of the screen.
    pub fn bottom_centre(self) -> (i32, i32) {
        let work = self.work_area();
        ((work.left + work.right) / 2, work.bottom - (BOTTOM_MARGIN * self.scale()).round() as i32)
    }

    /// Sizes the window to `width` x `height` logical pixels and moves it so
    /// its bottom centre sits on `anchor`, kept inside the screen, in one call
    /// (GPUI picks the new size up from WM_SIZE).
    pub fn place(self, anchor: (i32, i32), width: f32, height: f32) {
        let scale = self.scale();
        let work = self.work_area();
        // Windows keeps an invisible frame around the client area: add it so
        // GPUI gets exactly `width` x `height` to draw in.
        let (frame_w, frame_h) = self.frame_size();
        let w = (width * scale).round() as i32 + frame_w;
        let h = (height * scale).round() as i32 + frame_h;
        let x = (anchor.0 - w / 2).clamp(work.left, (work.right - w).max(work.left));
        let y = (anchor.1 - h).clamp(work.top, (work.bottom - h).max(work.top));
        unsafe {
            let _ = SetWindowPos(self.hwnd(), Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
    }

    /// Window size minus client size, in physical pixels.
    fn frame_size(self) -> (i32, i32) {
        let (mut window, mut client) = (RECT::default(), RECT::default());
        unsafe {
            if GetWindowRect(self.hwnd(), &mut window).is_err() || GetClientRect(self.hwnd(), &mut client).is_err() {
                return (0, 0);
            }
        }
        (
            (window.right - window.left) - (client.right - client.left),
            (window.bottom - window.top) - (client.bottom - client.top),
        )
    }

    /// Whether the mouse is over a `width` x `height` logical-pixel rectangle
    /// bottom-centred in the client area (the shape `set_region` uses).
    pub fn cursor_over(self, width: f32, height: f32, edge: Option<Edge>) -> bool {
        let scale = self.scale();
        unsafe {
            let hwnd = self.hwnd();
            let mut client = RECT::default();
            let mut origin = POINT { x: 0, y: 0 };
            let mut cursor = POINT::default();
            if GetClientRect(hwnd, &mut client).is_err()
                || !ClientToScreen(hwnd, &mut origin).as_bool()
                || GetCursorPos(&mut cursor).is_err()
            {
                return false;
            }
            let w = (width * scale).round() as i32;
            let h = (height * scale).round() as i32;
            let left = origin.x + (client.right - w) / 2;
            let top = if edge == Some(Edge::Top) { origin.y } else { origin.y + client.bottom - h };
            (left..left + w).contains(&cursor.x) && (top..top + h).contains(&cursor.y)
        }
    }

    /// Limits the window's clickable area to a `width` x `height`
    /// logical-pixel rectangle, bottom-centred in the client area. Clicks
    /// outside it go to the windows behind the island. The window is
    /// see-through anyway, so the rectangle does not need rounded corners
    /// (rounding it clipped the shapes inside).
    pub fn set_region(self, width: f32, height: f32, edge: Option<Edge>) {
        let scale = self.scale();
        unsafe {
            let hwnd = self.hwnd();
            let (mut window, mut client) = (RECT::default(), RECT::default());
            if GetWindowRect(hwnd, &mut window).is_err() || GetClientRect(hwnd, &mut client).is_err() {
                return;
            }
            // Client origin, relative to the window's top-left corner.
            let mut origin = POINT { x: 0, y: 0 };
            let _ = ClientToScreen(hwnd, &mut origin);
            let (ox, oy) = (origin.x - window.left, origin.y - window.top);

            let margin = (4.0 * scale).round() as i32;
            let w = (width * scale).round() as i32 + 2 * margin;
            let h = (height * scale).round() as i32 + margin;
            let left = ox + (client.right - w) / 2;
            let top = oy + client.bottom - h;
            let region = match edge {
                _ if width <= 0.0 => CreateRectRgn(0, 0, 0, 0),
                Some(Edge::Top) => CreateRectRgn(left, oy, left + w, oy + h),
                _ => CreateRectRgn(left, top, left + w, oy + client.bottom),
            };
            // The window owns the region from here on.
            let _ = SetWindowRgn(hwnd, Some(region), true);
        }
    }
}

fn app_name(path: &str) -> Option<String> {
    let file = path.rsplit('\\').next()?;
    let name = file.rsplit_once('.').map_or(file, |(name, _)| name);
    let known = match name.to_lowercase().as_str() {
        "explorer" | "searchhost" | "startmenuexperiencehost" | "shellexperiencehost" | "lockapp" => return None,
        "windowsterminal" | "openconsole" | "conhost" => "Terminal",
        "code" => "VS Code",
        "msedge" => "Edge",
        "winword" => "Word",
        "ms-teams" => "Teams",
        _ => "",
    };
    if !known.is_empty() {
        return Some(known.to_string());
    }
    let mut letters = name.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect())
}

#[cfg(test)]
mod tests {
    use super::app_name;

    #[test]
    fn apps_have_the_names_people_use() {
        let name = |path: &str| app_name(path);
        assert_eq!(name(r"C:\Programs\orca\orca.exe").as_deref(), Some("Orca"));
        assert_eq!(name(r"C:\Apps\WindowsTerminal.exe").as_deref(), Some("Terminal"));
        assert_eq!(name(r"C:\Windows\explorer.exe"), None);
    }
}
