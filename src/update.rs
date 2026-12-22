//! A newer version of Notchvox: looked for on GitHub once a day, unless the user said no,
//! and installed only when they click. The state is one for the whole app, as in
//! `agent::found`: the bar and the window both show it.
//!
//! GitHub gives the SHA-256 of the archive. It tells a damaged file, not a stolen
//! account: only a signed program would.

use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Context, bail, ensure};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::{journal, t};

const LATEST: &str = "https://api.github.com/repos/dev-toolings-private/notchvox/releases/latest";
/// Nothing is ever downloaded from elsewhere.
const FILES: &str = "https://github.com/dev-toolings-private/notchvox/releases/download/";
/// Of this program.
pub const MINE: &str = env!("CARGO_PKG_VERSION");

const EVERY: Duration = Duration::from_secs(24 * 3600);
/// After a look that failed: no network yet, often.
const AGAIN: Duration = Duration::from_secs(3600);
const CONNECT: Duration = Duration::from_secs(10);
const ANSWER: Duration = Duration::from_secs(30);
const DOWNLOAD: Duration = Duration::from_secs(15 * 60);
/// The archive is about 10 MB.
const MOST: u64 = 300 * 1024 * 1024;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// Tells the program that starts after an update which version was expected.
const UPDATED: &str = "NOTCHVOX_UPDATED";

#[derive(Clone, Debug, Default, PartialEq)]
pub enum State {
    /// Nothing newer, as far as we know.
    #[default]
    Nothing,
    Found,
    /// How much of it is there, out of 100.
    Loading(u8),
    /// Checked and unpacked: Notchvox only has to start again.
    Ready,
    /// Why.
    Failed(String),
}

#[derive(Clone, Debug, PartialEq)]
struct Release {
    version: String,
    url: String,
    sha256: String,
    size: u64,
}

struct Memory {
    state: State,
    release: Option<Release>,
    /// Where the new version was unpacked.
    unpacked: Option<PathBuf>,
    /// `None`: now.
    next: Option<Instant>,
    looking: bool,
    /// When GitHub was last asked, and whether it answered.
    looked: Option<(String, bool)>,
    /// Changes when the user no longer wants to look: a late answer is dropped.
    wanted: u32,
}

static MEMORY: Mutex<Memory> = Mutex::new(Memory {
    state: State::Nothing,
    release: None,
    unpacked: None,
    next: None,
    looking: false,
    looked: None,
    wanted: 0,
});

fn with<T>(change: impl FnOnce(&mut Memory) -> T) -> T {
    change(&mut MEMORY.lock().unwrap_or_else(|broken| broken.into_inner()))
}

pub fn state() -> State {
    with(|memory| memory.state.clone())
}

/// Of the newer one.
pub fn version() -> String {
    with(|memory| memory.release.as_ref().map(|release| release.version.clone()).unwrap_or_default())
}

/// What is known, in a sentence, next to the version of this program.
pub fn says() -> String {
    let (state, version) = (state(), version());
    let (looking, looked) = with(|memory| (memory.looking, memory.looked.clone()));
    match state {
        State::Found | State::Loading(_) | State::Ready => t!("update.available", version = version),
        State::Failed(error) => t!("update.failed", error = error),
        State::Nothing if looking => t!("update.looking").into(),
        State::Nothing => match looked {
            Some((when, true)) => t!("update.up_to_date", when = when),
            Some((when, false)) => t!("update.no_answer", when = when),
            None if is_installed() => t!("update.never").into(),
            None => t!("update.from_sources").into(),
        },
    }
}

/// The user asks: even when the search is turned off, and whenever the last one was.
pub fn look_now() {
    with(|memory| memory.next = None);
    look_sometimes();
}

/// Looks for a newer version when it is time to. Cheap otherwise: called all the time.
pub fn look_sometimes() {
    let wanted = with(|memory| {
        let idle = matches!(memory.state, State::Nothing | State::Found);
        if !idle || memory.looking || memory.next.is_some_and(|next| Instant::now() < next) {
            return None;
        }
        memory.looking = true;
        Some(memory.wanted)
    });
    let Some(wanted) = wanted else { return };
    if installed_in().is_none() {
        // Built from the sources: it is not ours to replace.
        return with(|memory| (memory.looking, memory.next) = (false, Some(Instant::now() + EVERY)));
    }
    std::thread::spawn(move || {
        let found = look();
        with(|memory| {
            memory.looking = false;
            memory.next = Some(Instant::now() + if found.is_ok() { EVERY } else { AGAIN });
            let now = journal::now();
            memory.looked = Some((now.rsplit_once(':').map_or(now.clone(), |(when, _)| when.into()), found.is_ok()));
            // A click may have come first: that release is being downloaded.
            if memory.wanted != wanted || !matches!(memory.state, State::Nothing | State::Found) {
                return;
            }
            match found {
                Ok(release) => {
                    memory.state = if release.is_some() { State::Found } else { State::Nothing };
                    memory.release = release;
                }
                Err(err) => journal::note(t!("journal.no_update", error = format_args!("{err:#}"))),
            }
        });
    });
}

/// The user turned the search off, or on again.
pub fn forget() {
    with(|memory| {
        memory.wanted += 1;
        memory.next = None;
        if matches!(memory.state, State::Found | State::Failed(_)) {
            (memory.state, memory.release) = (State::Nothing, None);
        }
    });
}

/// Downloads the newer version. Does nothing when that is under way.
pub fn start() {
    let release = with(|memory| {
        if !matches!(memory.state, State::Found | State::Failed(_)) {
            return None;
        }
        let release = memory.release.clone()?;
        memory.state = State::Loading(0);
        Some(release)
    });
    let Some(release) = release else { return };
    std::thread::spawn(move || {
        let result = fetch(&release, |percent| with(|memory| memory.state = State::Loading(percent)))
            .and_then(|archive| unpack(&archive, &release.version, &staging()));
        with(|memory| match result {
            Ok(folder) => (memory.unpacked, memory.state) = (Some(folder), State::Ready),
            Err(err) => memory.state = State::Failed(format!("{err:#}")),
        });
    });
}

/// Replaces the program once this one has quit, then starts the new one. `false`: it is
/// already under way, or it could not and `state` says why.
pub fn install() -> bool {
    // Taken: a second click must not start a second installation.
    let Some(from) = with(|memory| memory.unpacked.take()) else { return false };
    let to = installed_in().context("install.ps1 is missing");
    let done = to.and_then(|to| replace(&from, &to, &version()));
    if let Err(err) = &done {
        with(|memory| memory.state = State::Failed(format!("{err:#}")));
    }
    done.is_ok()
}

/// What to tell after an update: this program is the new version, or still the old one.
pub fn just_done() -> Option<String> {
    let wanted = std::env::var(UPDATED).ok()?;
    Some(outcome(&wanted, MINE))
}

fn outcome(wanted: &str, mine: &str) -> String {
    if wanted == mine { t!("update.done", version = mine) } else { t!("update.not_installed", version = wanted) }
}

/// Shows a state without the network, for a screenshot.
pub fn pretend(state: State) {
    let release = Release { version: "0.2.0".into(), url: String::new(), sha256: String::new(), size: 0 };
    with(|memory| (memory.state, memory.release) = (state, Some(release)));
}

/// `install.ps1` put it there: it can be updated.
pub fn is_installed() -> bool {
    installed_in().is_some()
}

/// The folder of this program, when `install.ps1` put it there: it leaves itself beside.
fn installed_in() -> Option<PathBuf> {
    let folder = std::env::current_exe().ok()?.parent()?.to_path_buf();
    folder.join("install.ps1").is_file().then_some(folder)
}

// -------------------------------------------------------------------- GitHub

#[derive(Deserialize)]
struct Latest {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    digest: Option<String>,
    size: u64,
}

fn agent(limit: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(CONNECT))
        .timeout_global(Some(limit))
        .https_only(true)
        // GitHub wants a name. It is not told which version asks.
        .user_agent("notchvox")
        .build()
        .into()
}

fn look() -> anyhow::Result<Option<Release>> {
    let mut answer = agent(ANSWER).get(LATEST).header("accept", "application/vnd.github+json").call()?;
    newer(answer.body_mut().read_json()?, MINE)
}

/// « 0.1.2 », without a suffix: a trial version is never offered.
fn numbers(version: &str) -> Option<[u32; 3]> {
    let parts: Vec<u32> = version.split('.').map(|part| part.parse().ok()).collect::<Option<_>>()?;
    parts.try_into().ok()
}

fn archive_name(version: &str) -> String {
    format!("notchvox-{version}-windows-x64")
}

fn newer(latest: Latest, mine: &str) -> anyhow::Result<Option<Release>> {
    let version = latest.tag_name.trim_start_matches('v').to_string();
    let theirs = numbers(&version).with_context(|| format!("unknown version {version}"))?;
    if numbers(mine).is_none_or(|mine| theirs <= mine) {
        return Ok(None);
    }
    let name = archive_name(&version) + ".zip";
    let asset = latest.assets.into_iter().find(|asset| asset.name == name).with_context(|| format!("no {name}"))?;
    ensure!(asset.browser_download_url.starts_with(FILES), "{name} is somewhere else");
    let sha256 = asset.digest.as_deref().and_then(|digest| digest.strip_prefix("sha256:"));
    let sha256 = sha256.with_context(|| format!("{name} has no SHA-256"))?.to_lowercase();
    Ok(Some(Release { version, url: asset.browser_download_url, sha256, size: asset.size }))
}

fn fetch(release: &Release, told: impl Fn(u8)) -> anyhow::Result<Vec<u8>> {
    ensure!(release.size <= MOST, t!("update.damaged"));
    let answer = agent(DOWNLOAD).get(&release.url).call().context(t!("update.unreachable"))?;
    let body = answer.into_body().into_with_config().limit(MOST).reader();
    let archive = read_all(body, release.size, told).context(t!("update.unreachable"))?;
    ensure!(is_whole(&archive, &release.sha256), t!("update.damaged"));
    Ok(archive)
}

fn read_all(mut body: impl Read, size: u64, told: impl Fn(u8)) -> std::io::Result<Vec<u8>> {
    let (mut all, mut some, mut last) = (Vec::new(), vec![0; 64 * 1024], 0);
    loop {
        let read = body.read(&mut some)?;
        if read == 0 {
            return Ok(all);
        }
        all.extend_from_slice(&some[..read]);
        let percent = (all.len() as u64 * 100 / size.max(1)).min(100) as u8;
        if percent != last {
            last = percent;
            told(percent);
        }
    }
}

fn is_whole(archive: &[u8], sha256: &str) -> bool {
    let found: String = Sha256::digest(archive).iter().map(|byte| format!("{byte:02x}")).collect();
    found == sha256
}

// -------------------------------------------------------------------- Windows

fn staging() -> PathBuf {
    std::env::temp_dir().join(format!("notchvox-update-{}", std::process::id()))
}

/// By its full path: a `tar.exe` found elsewhere must not run in its place.
fn of_windows(program: &str) -> PathBuf {
    let windows = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    windows.join("System32").join(program)
}

/// The folder where the installer of the new version is.
fn unpack(archive: &[u8], version: &str, stage: &Path) -> anyhow::Result<PathBuf> {
    // Left by a try that failed.
    if stage.exists() {
        std::fs::remove_dir_all(stage)?;
    }
    std::fs::create_dir_all(stage)?;
    let zip = stage.join("notchvox.zip");
    std::fs::write(&zip, archive)?;
    // Windows' own `tar` reads zip archives.
    let done = Command::new(of_windows("tar.exe"))
        .arg("-xf")
        .arg(&zip)
        .arg("-C")
        .arg(stage)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .output()?;
    if !done.status.success() {
        bail!("tar: {}", String::from_utf8_lossy(&done.stderr).trim());
    }
    let folder = stage.join(archive_name(version));
    for file in ["install.ps1", "notchvox.exe"] {
        ensure!(folder.join(file).is_file(), "{file} is missing");
    }
    Ok(folder)
}

/// Runs after this program: waits for its end, then hands over to the installer of the
/// new version. That one only gets to the folder of the program: its shortcut goes with
/// the temporary files and it finds no entry to start with Windows, so what the user
/// removed or chose does not come back. Whatever happens, a Notchvox starts again.
const REPLACE: &str = r#"
$to = $env:NOTCHVOX_UPDATE_TO
$from = $env:NOTCHVOX_UPDATE_FROM
$stage = Split-Path $from
$exe = Join-Path $to 'notchvox.exe'
try { Wait-Process -Id $env:NOTCHVOX_UPDATE_PID -Timeout 15 -ErrorAction Stop } catch { }
try {
    & (Join-Path $from 'install.ps1') -Destination $to -StartMenu (Join-Path $stage 'menu') -RunKey 'HKCU:\Software\Notchvox\None'
} catch { }
$running = Get-Process -Name notchvox -ErrorAction SilentlyContinue | Where-Object { $_.Path -ieq $exe }
if (-not $running) { Start-Process -FilePath $exe -WorkingDirectory $to }
Remove-Item -LiteralPath $stage -Recurse -Force -ErrorAction SilentlyContinue
"#;

fn replace(from: &Path, to: &Path, version: &str) -> anyhow::Result<()> {
    Command::new(of_windows(r"WindowsPowerShell\v1.0\powershell.exe"))
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", REPLACE])
        // Not written in the script: a folder's name must not be read as code.
        .env("NOTCHVOX_UPDATE_FROM", from)
        .env("NOTCHVOX_UPDATE_TO", to)
        .env("NOTCHVOX_UPDATE_PID", std::process::id().to_string())
        .env(UPDATED, version)
        .current_dir(to)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn latest(tag: &str, name: &str, url: &str, digest: Option<&str>) -> Latest {
        let asset = Asset {
            name: name.into(),
            browser_download_url: url.into(),
            digest: digest.map(String::from),
            size: 10,
        };
        Latest { tag_name: tag.into(), assets: vec![asset] }
    }

    fn good(tag: &str) -> Latest {
        let name = archive_name(tag.trim_start_matches('v')) + ".zip";
        latest(tag, &name, &format!("{FILES}{tag}/{name}"), Some("sha256:AB12"))
    }

    #[test]
    fn only_a_newer_version_is_offered() {
        let offered = |tag: &str, mine: &str| newer(good(tag), mine).unwrap().map(|release| release.version);
        assert_eq!(offered("v0.1.2", "0.1.1").as_deref(), Some("0.1.2"));
        // Numbers, not letters.
        assert_eq!(offered("v0.1.10", "0.1.9").as_deref(), Some("0.1.10"));
        assert_eq!(offered("v1.0.0", "0.9.9").as_deref(), Some("1.0.0"));
        assert_eq!(offered("v0.1.1", "0.1.1"), None);
        assert_eq!(offered("v0.1.1", "0.2.0"), None);
        assert!(newer(good("v0.2.0-beta"), "0.1.1").is_err());
    }

    #[test]
    fn what_cannot_be_checked_is_not_offered() {
        let name = "notchvox-0.1.2-windows-x64.zip";
        let here = format!("{FILES}v0.1.2/{name}");
        assert_eq!(newer(good("v0.1.2"), "0.1.1").unwrap().unwrap().sha256, "ab12");
        assert!(newer(latest("v0.1.2", name, &here, None), "0.1.1").is_err());
        assert!(newer(latest("v0.1.2", name, &here, Some("md5:1")), "0.1.1").is_err());
        assert!(newer(latest("v0.1.2", "other.zip", &here, Some("sha256:1")), "0.1.1").is_err());
        let elsewhere = "https://example.com/notchvox.zip";
        assert!(newer(latest("v0.1.2", name, elsewhere, Some("sha256:1")), "0.1.1").is_err());
    }

    #[test]
    fn a_damaged_archive_is_refused() {
        let sha256 = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(is_whole(b"abc", sha256));
        assert!(!is_whole(b"abd", sha256));
    }

    #[test]
    fn the_download_says_how_far_it_is() {
        let told = std::cell::RefCell::new(vec![]);
        let body = vec![7; 200 * 1024];
        let read = read_all(&body[..], body.len() as u64, |percent| told.borrow_mut().push(percent)).unwrap();
        assert_eq!(read, body);
        assert_eq!(told.borrow().last(), Some(&100));
        assert!(told.borrow().is_sorted());
        // A size that GitHub got wrong.
        assert_eq!(read_all(&body[..], 0, |percent| assert!(percent <= 100)).unwrap(), body);
    }

    #[test]
    fn what_is_not_an_archive_does_not_unpack() {
        let stage = std::env::temp_dir().join(format!("notchvox-test-unpack-{}", std::process::id()));
        assert!(unpack(b"not a zip", "0.1.2", &stage).is_err());
        let _ = std::fs::remove_dir_all(stage);
    }

    #[test]
    fn a_failed_installation_is_told() {
        assert!(outcome("0.1.2", "0.1.2").contains("0.1.2"));
        assert_ne!(outcome("0.1.2", "0.1.2"), outcome("0.1.2", "0.1.1"));
    }

    /// Asks GitHub: `cargo test update -- --ignored`.
    #[test]
    #[ignore = "uses the network"]
    fn the_published_version_downloads_and_unpacks() {
        let mut answer = agent(ANSWER).get(LATEST).call().unwrap();
        let release = newer(answer.body_mut().read_json().unwrap(), "0.0.1").unwrap().unwrap();
        let archive = fetch(&release, |_| {}).unwrap();
        let stage = std::env::temp_dir().join(format!("notchvox-test-release-{}", std::process::id()));
        assert!(unpack(&archive, &release.version, &stage).unwrap().join("notchvox.exe").is_file());
        std::fs::remove_dir_all(stage).unwrap();
        let wrong = Release { sha256: "0".repeat(64), ..release };
        assert!(fetch(&wrong, |_| {}).is_err());
    }
}
