//! Starting with Windows: a value named `Notchvox` in the user's `Run` key, the one Task
//! Manager and Settings → Apps → Startup list. Their own switch lives in
//! `StartupApproved`: turned off there, Notchvox shows it off too, and turning it on
//! here clears it. The registry is the only record: no line in `config.toml`.

use std::path::{Path, PathBuf};

use anyhow::Result;
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_ROUTINE_FLAGS, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ,
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};
use windows::core::HSTRING;

const NAME: &str = "Notchvox";

/// Where Windows looks, under `HKEY_CURRENT_USER`.
struct Keys {
    /// The name of the value, which Task Manager shows.
    name: &'static str,
    run: &'static str,
    approved: &'static str,
}

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

const WINDOWS: Keys = Keys { name: NAME, run: RUN, approved: APPROVED };
/// The app was called Murmure until 0.1.0.
const BEFORE: Keys = Keys { name: "Murmure", run: RUN, approved: APPROVED };

/// Notchvox opens when the user signs in.
pub fn is_on() -> bool {
    WINDOWS.is_on()
}

/// From now on, this very program opens at sign-in, or nothing does.
pub fn set(on: bool) -> Result<()> {
    WINDOWS.set(on, &std::env::current_exe()?)
}

/// Notchvox moved since it was told to start: the next sign-in would find nothing, so
/// this program takes its place. One that is still there is left alone.
pub fn follow() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = WINDOWS.adopt(&BEFORE, &exe);
        let _ = WINDOWS.follow(&exe);
    }
}

impl Keys {
    fn is_on(&self) -> bool {
        // Task Manager writes 02 (or 06) to allow and 03 (or 07) to refuse.
        let allowed = read(self.approved, self.name, RRF_RT_REG_BINARY)
            .is_none_or(|data| data.first().is_none_or(|b| b % 2 == 0));
        self.command().is_some() && allowed
    }

    fn set(&self, on: bool, exe: &Path) -> Result<()> {
        // Else Task Manager's switch would keep it off.
        delete(self.approved, self.name)?;
        if on {
            write(self.run, self.name, &command(exe))
        } else {
            delete(self.run, self.name)
        }
    }

    /// Takes over from the entry the app had under its former name: that one would
    /// start the old program, or nothing. On only if that one was.
    fn adopt(&self, before: &Keys, exe: &Path) -> Result<()> {
        if before.command().is_none() {
            return Ok(());
        }
        let was_on = before.is_on();
        before.set(false, exe)?;
        if was_on && self.command().is_none() {
            self.set(true, exe)?;
        }
        Ok(())
    }

    fn follow(&self, exe: &Path) -> Result<()> {
        match self.command() {
            Some(stored) if !program(&stored).exists() => write(self.run, self.name, &command(exe)),
            _ => Ok(()),
        }
    }

    fn command(&self) -> Option<String> {
        let data = read(self.run, self.name, RRF_RT_REG_SZ)?;
        let wide: Vec<u16> = data
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        Some(
            String::from_utf16_lossy(&wide)
                .trim_end_matches('\0')
                .to_string(),
        )
    }
}

/// Quoted, for a path with spaces.
fn command(exe: &Path) -> String {
    format!("\"{}\"", exe.display())
}

fn program(command: &str) -> PathBuf {
    let command = command.trim();
    match command
        .strip_prefix('"')
        .and_then(|rest| rest.split_once('"'))
    {
        Some((path, _)) => path.into(),
        None => command.into(),
    }
}

fn read(key: &str, name: &str, kind: REG_ROUTINE_FLAGS) -> Option<Vec<u8>> {
    let (key, name) = (HSTRING::from(key), HSTRING::from(name));
    let mut size = 0u32;
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &key,
            &name,
            kind,
            None,
            None,
            Some(&mut size),
        )
    }
    .ok()
    .ok()?;
    let mut data = vec![0u8; size as usize];
    let at = Some(data.as_mut_ptr().cast());
    unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            &key,
            &name,
            kind,
            None,
            at,
            Some(&mut size),
        )
    }
    .ok()
    .ok()?;
    data.truncate(size as usize);
    Some(data)
}

fn write(key: &str, name: &str, value: &str) -> Result<()> {
    let wide: Vec<u16> = value.encode_utf16().chain([0]).collect();
    let bytes = (wide.len() * 2) as u32;
    let (key, name) = (HSTRING::from(key), HSTRING::from(name));
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            &key,
            &name,
            REG_SZ.0,
            Some(wide.as_ptr().cast()),
            bytes,
        )
    }
    .ok()?;
    Ok(())
}

/// Nothing to delete is fine.
fn delete(key: &str, name: &str) -> Result<()> {
    let (key, name) = (HSTRING::from(key), HSTRING::from(name));
    match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &key, &name) } {
        ERROR_FILE_NOT_FOUND => Ok(()),
        result => Ok(result.ok()?),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Registry::{REG_BINARY, RegDeleteKeyW, RegDeleteTreeW};

    const ROOT: &str = r"Software\Notchvox-tests";
    const TEST: Keys = Keys {
        name: NAME,
        run: r"Software\Notchvox-tests\Run",
        approved: r"Software\Notchvox-tests\Approved",
    };

    fn clean() {
        let root = HSTRING::from(ROOT);
        unsafe {
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, &root);
            let _ = RegDeleteKeyW(HKEY_CURRENT_USER, &root);
        }
    }

    fn refuse_in_task_manager() {
        let (key, name) = (HSTRING::from(TEST.approved), HSTRING::from(NAME));
        let data = [3u8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        let at = Some(data.as_ptr().cast());
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                &key,
                &name,
                REG_BINARY.0,
                at,
                data.len() as u32,
            )
        }
        .ok()
        .unwrap();
    }

    // One test, so that nothing else writes these keys meanwhile.
    #[test]
    fn starts_stops_respects_task_manager_and_follows_the_program() {
        clean();
        let here = std::env::current_exe().unwrap();
        assert!(!TEST.is_on());

        TEST.set(true, &here).unwrap();
        assert!(TEST.is_on());
        assert_eq!(program(&TEST.command().unwrap()), here);
        TEST.set(false, &here).unwrap();
        assert!(!TEST.is_on() && TEST.command().is_none());
        TEST.set(false, &here).unwrap();

        TEST.set(true, &here).unwrap();
        refuse_in_task_manager();
        assert!(!TEST.is_on());
        TEST.set(true, &here).unwrap();
        assert!(TEST.is_on());

        write(TEST.run, NAME, r#""C:\nowhere\notchvox.exe""#).unwrap();
        TEST.follow(&here).unwrap();
        assert_eq!(program(&TEST.command().unwrap()), here);
        let other = here.with_file_name("cargo-test-not-notchvox.exe");
        TEST.follow(&other).unwrap();
        assert_eq!(program(&TEST.command().unwrap()), here);

        // Under its former name the app started with Windows: the new name takes over,
        // and the old entry is gone. Turned off, it stays off.
        const OLD: Keys = Keys { name: "Murmure", run: TEST.run, approved: TEST.approved };
        TEST.set(false, &here).unwrap();
        write(OLD.run, OLD.name, r#""C:\old\murmure.exe""#).unwrap();
        TEST.adopt(&OLD, &here).unwrap();
        assert!(TEST.is_on() && OLD.command().is_none());
        assert_eq!(program(&TEST.command().unwrap()), here);
        TEST.set(false, &here).unwrap();
        TEST.adopt(&OLD, &here).unwrap();
        assert!(!TEST.is_on());

        clean();
    }

    #[test]
    fn the_program_is_read_out_of_its_command() {
        assert_eq!(
            program(r#""C:\Program Files\Notchvox\notchvox.exe" --quiet"#),
            Path::new(r"C:\Program Files\Notchvox\notchvox.exe")
        );
        assert_eq!(program(r"C:\notchvox.exe"), Path::new(r"C:\notchvox.exe"));
    }
}
