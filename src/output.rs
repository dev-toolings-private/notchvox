//! The sound output of Windows, to give it back as it was: opening the microphone
//! of a Bluetooth headset may make Windows send all the sound somewhere else.
//!
//! Reading the output is documented. Changing it is not: `IPolicyConfig` is what
//! Windows' own settings use, unchanged since Windows 7. Should it go away, nothing
//! is restored and everything else works.

use std::ffi::c_void;
use std::sync::Mutex;

use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, ERole, IMMDeviceEnumerator, MMDeviceEnumerator, eCommunications, eConsole, eMultimedia,
    eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows_core::{GUID, HRESULT, HSTRING, IUnknown, PCWSTR, Result, interface};

use crate::{journal, t};

/// Windows has one output per use: sounds, music, calls.
const USES: [ERole; 3] = [eConsole, eMultimedia, eCommunications];

#[interface("f8679f50-850a-41cf-9c72-430f290290c8")]
unsafe trait IPolicyConfig: IUnknown {
    // Ten methods that are not used here, to reach the next one.
    unsafe fn unused_1(&self) -> HRESULT;
    unsafe fn unused_2(&self) -> HRESULT;
    unsafe fn unused_3(&self) -> HRESULT;
    unsafe fn unused_4(&self) -> HRESULT;
    unsafe fn unused_5(&self) -> HRESULT;
    unsafe fn unused_6(&self) -> HRESULT;
    unsafe fn unused_7(&self) -> HRESULT;
    unsafe fn unused_8(&self) -> HRESULT;
    unsafe fn unused_9(&self) -> HRESULT;
    unsafe fn unused_10(&self) -> HRESULT;
    unsafe fn set_default_endpoint(&self, device: PCWSTR, role: ERole) -> HRESULT;
}
const POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);

/// The devices in use, one per entry of `USES`.
#[derive(Clone, Debug, PartialEq)]
pub struct Output([Option<String>; 3]);

/// What to do about the output, seen from one use of the microphone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Moment {
    /// Windows may move the sound: that is not the user's doing.
    Switching,
    /// Any change is the user's.
    Steady,
}

struct Kept {
    before: Output,
    /// The devices that were there. One that has just arrived is a headset put on:
    /// Windows is right to follow it.
    known: Vec<String>,
    /// Once is enough for the opening, and once for the closing: after that, whoever
    /// insists is right.
    restored: bool,
    /// Openings of the microphone that share this: one may start while the last
    /// one is still being watched.
    users: usize,
}

static KEPT: Mutex<Option<Kept>> = Mutex::new(None);

/// Keeps the output in place around one use of the microphone.
pub struct Guard(());

impl Guard {
    pub fn new() -> Self {
        let (now, known) = (current(), active());
        let mut kept = KEPT.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        match (&mut *kept, now) {
            (Some(kept), _) => {
                kept.users += 1;
                kept.restored = false;
            }
            (none, Some(before)) => *none = Some(Kept { before, known, restored: false, users: 1 }),
            _ => {}
        }
        Self(())
    }

    /// The microphone closes: Windows may move the sound once more, even after a short
    /// recording where it had already been put back.
    pub fn closing(&self) {
        if let Some(kept) = &mut *KEPT.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) {
            kept.closing();
        }
    }

    pub fn check(&self, moment: Moment) {
        let Some(now) = current() else { return };
        let there = active();
        let mut kept = KEPT.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(kept) = &mut *kept else { return };
        if kept.puts_back(moment, now, there) && restore(&kept.before) {
            kept.restored = true;
            journal::note(t!("journal.output_restored"));
        }
    }
}

impl Kept {
    fn closing(&mut self) {
        self.restored = false;
    }

    /// Follows the user's choices, and tells when Windows' are to be undone.
    fn puts_back(&mut self, moment: Moment, now: Output, there: Vec<String>) -> bool {
        let all_in = |output: &Output, list: &[String]| output.0.iter().flatten().all(|device| list.contains(device));
        let follow = match moment {
            // A headset that drops out is still the one to come back to.
            Moment::Steady => all_in(&self.before, &there),
            Moment::Switching => !all_in(&now, &self.known),
        };
        if follow {
            (self.before, self.known, self.restored) = (now, there, false);
            return false;
        }
        moment == Moment::Switching && !self.restored && self.before != now
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        let mut kept = KEPT.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(inside) = &mut *kept {
            inside.users -= 1;
            if inside.users == 0 {
                *kept = None;
            }
        }
    }
}

struct Com(bool);

impl Com {
    fn init() -> Self {
        // SAFETY: balanced below. An error means that the thread already chose another
        // mode, which serves as well.
        Self(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: only after a successful call above, on the same thread.
            unsafe { CoUninitialize() }
        }
    }
}

/// Not from the UI thread: it may wait for Windows.
pub fn current() -> Option<Output> {
    let _com = Com::init();
    let devices = devices().ok()?;
    let output = Output(USES.map(|role| {
        // SAFETY: plain query. Windows allocates the name, which is freed once.
        unsafe {
            let id = devices.GetDefaultAudioEndpoint(eRender, role).ok()?.GetId().ok()?;
            let text = id.to_string().ok();
            CoTaskMemFree(Some(id.0 as *const c_void));
            text
        }
    }));
    output.0.iter().any(Option::is_some).then_some(output)
}

/// Gives Windows its outputs back. `true` when something had changed and is now as
/// before. A device that has left cannot come back this way.
pub fn restore(before: &Output) -> bool {
    let Some(now) = current() else { return false };
    let _com = Com::init();
    let mut restored = false;
    for ((role, before), now) in USES.into_iter().zip(&before.0).zip(&now.0) {
        let Some(before) = before.as_ref().filter(|before| Some(*before) != now.as_ref()) else { continue };
        restored |= is_there(before) && set(before, role).is_ok();
    }
    restored
}

/// The outputs that are plugged in.
fn active() -> Vec<String> {
    let _com = Com::init();
    let list = || -> Result<Vec<String>> {
        // SAFETY: plain queries. Windows allocates each name, which is freed once.
        unsafe {
            let list = devices()?.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
            let name = |at| {
                let id = list.Item(at).ok()?.GetId().ok()?;
                let text = id.to_string().ok();
                CoTaskMemFree(Some(id.0 as *const c_void));
                text
            };
            Ok((0..list.GetCount()?).filter_map(name).collect())
        }
    };
    list().unwrap_or_default()
}

fn devices() -> Result<IMMDeviceEnumerator> {
    // SAFETY: COM is initialised by the callers.
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

fn is_there(device: &str) -> bool {
    let state = devices().and_then(|devices| {
        // SAFETY: plain query; the name outlives the call.
        unsafe { devices.GetDevice(&HSTRING::from(device))?.GetState() }
    });
    state.is_ok_and(|state| state == DEVICE_STATE_ACTIVE)
}

fn set(device: &str, role: ERole) -> Result<()> {
    let name = HSTRING::from(device);
    // SAFETY: the interface has this shape since Windows 7; the name outlives the call.
    unsafe {
        let policy: IPolicyConfig = CoCreateInstance(&POLICY_CONFIG, None, CLSCTX_ALL)?;
        policy.set_default_endpoint(PCWSTR(name.as_ptr()), role).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn output(name: &str) -> Output {
        Output([Some(name.into()), Some(name.into()), None])
    }

    fn list(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    fn kept(before: &str, known: &[&str]) -> Kept {
        Kept { before: output(before), known: list(known), restored: false, users: 1 }
    }

    #[test]
    fn windows_is_undone_once_and_the_user_never() {
        let all = ["airpods", "screen", "speakers"];
        let mut kept = kept("airpods", &all);
        assert!(!kept.puts_back(Moment::Switching, output("airpods"), list(&all)));
        assert!(kept.puts_back(Moment::Switching, output("screen"), list(&all)));
        kept.restored = true;
        assert!(!kept.puts_back(Moment::Switching, output("screen"), list(&all)));
        // A short recording: Windows moves the sound again as the microphone closes.
        kept.closing();
        assert!(kept.puts_back(Moment::Switching, output("screen"), list(&all)));
        // Chosen by the user while the microphone is open: this is what comes back.
        assert!(!kept.puts_back(Moment::Steady, output("speakers"), list(&all)));
        assert!(kept.puts_back(Moment::Switching, output("screen"), list(&all)));
        assert_eq!(kept.before, output("speakers"));
    }

    #[test]
    fn a_headset_that_arrives_is_followed() {
        let mut kept = kept("screen", &["screen"]);
        assert!(!kept.puts_back(Moment::Switching, output("airpods"), list(&["airpods", "screen"])));
        assert_eq!(kept.before, output("airpods"));
    }

    #[test]
    fn a_headset_that_drops_out_is_still_the_one_to_come_back_to() {
        let mut kept = kept("airpods", &["airpods", "screen"]);
        assert!(!kept.puts_back(Moment::Steady, output("screen"), list(&["screen"])));
        assert_eq!(kept.before, output("airpods"));
        // Back, but Windows stayed on the screen.
        assert!(kept.puts_back(Moment::Switching, output("screen"), list(&["airpods", "screen"])));
    }

    /// Nothing changes here: what is already in place is left alone.
    #[test]
    fn an_output_that_did_not_change_is_not_touched() {
        let Some(now) = current() else { return };
        assert!(!restore(&now));
        assert_eq!(current(), Some(now));
        // A headset that has left.
        assert!(!restore(&Output([Some("{0.0.0.00000000}.{gone}".into()), None, None])));
    }
}
