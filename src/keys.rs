//! API keys. Either in the `.env` file of the folder Notchvox is started from,
//! which git ignores, or typed into the bar and kept by the Windows Credential
//! Manager, encrypted for this Windows account. Never in a log.

use std::io;

use windows::Win32::Foundation::{ERROR_NOT_FOUND, FILETIME};
use windows::Win32::Security::Credentials::{
    CRED_FLAGS, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW,
    CredWriteW,
};
use windows::core::{HSTRING, PWSTR};

fn target(provider: &str) -> HSTRING {
    HSTRING::from(format!("notchvox/{provider}"))
}

/// Where the app kept it when it was called Murmure, until 0.1.0.
fn former_target(provider: &str) -> HSTRING {
    HSTRING::from(format!("murmure/{provider}"))
}

/// The key of `provider`, whose name in `.env` is `variable`. The file wins: it is
/// the one the user sees. Real environment variables are ignored on purpose, they
/// were set for other programs.
pub fn get(provider: &str, variable: &str) -> Option<String> {
    in_file(variable).or_else(|| saved(provider))
}

pub fn in_file(variable: &str) -> Option<String> {
    read(&std::fs::read_to_string(".env").ok()?, variable)
}

fn read(file: &str, variable: &str) -> Option<String> {
    let lines = file.trim_start_matches('\u{feff}').lines();
    let mut values = lines.filter_map(|line| {
        let (name, value) = line.trim().trim_start_matches("export ").split_once('=')?;
        (name.trim() == variable).then(|| value.trim().trim_matches(['"', '\'']).trim())
    });
    values.next_back().filter(|value| !value.is_empty()).map(String::from)
}

/// A key kept under the app's former name moves to the new one, then leaves the old.
fn saved(provider: &str) -> Option<String> {
    kept(&target(provider)).or_else(|| {
        let key = kept(&former_target(provider))?;
        if set(provider, &key).is_ok() {
            // SAFETY: a plain deletion by name; nothing to delete is fine.
            let _ = unsafe { CredDeleteW(&former_target(provider), CRED_TYPE_GENERIC, None) };
        }
        Some(key)
    })
}

fn kept(target: &HSTRING) -> Option<String> {
    let mut found: *mut CREDENTIALW = std::ptr::null_mut();
    // SAFETY: `found` is only read when the call succeeds, then freed once.
    unsafe {
        CredReadW(target, CRED_TYPE_GENERIC, None, &mut found).ok()?;
        let credential = &*found;
        let bytes = match credential.CredentialBlobSize {
            0 => Vec::new(),
            size => std::slice::from_raw_parts(credential.CredentialBlob, size as usize).to_vec(),
        };
        CredFree(found.cast());
        String::from_utf8(bytes).ok().filter(|key| !key.is_empty())
    }
}

/// An empty key erases the saved one.
pub fn set(provider: &str, key: &str) -> io::Result<()> {
    put(&target(provider), key)
}

fn put(target: &HSTRING, key: &str) -> io::Result<()> {
    let mut name: Vec<u16> = target.iter().copied().chain([0]).collect();
    let mut blob = key.as_bytes().to_vec();
    // SAFETY: both buffers outlive the calls, and Windows copies them.
    let done = unsafe {
        if key.is_empty() {
            match CredDeleteW(target, CRED_TYPE_GENERIC, None) {
                Err(err) if err.code() == ERROR_NOT_FOUND.to_hresult() => Ok(()),
                other => other,
            }
        } else {
            let credential = CREDENTIALW {
                Flags: CRED_FLAGS(0),
                Type: CRED_TYPE_GENERIC,
                TargetName: PWSTR(name.as_mut_ptr()),
                LastWritten: FILETIME::default(),
                CredentialBlobSize: blob.len() as u32,
                CredentialBlob: blob.as_mut_ptr(),
                Persist: CRED_PERSIST_LOCAL_MACHINE,
                ..Default::default()
            };
            CredWriteW(&credential, 0)
        }
    };
    done.map_err(|err| io::Error::other(err.message()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_dotenv_file() {
        let file =
            "\u{feff}OPENAI_API_KEY = \"sk-1\"\r\n# GROQ_API_KEY=non\r\nexport MISTRAL_API_KEY=abc=\r\nVIDE=\r\n";
        assert_eq!(read(file, "OPENAI_API_KEY").as_deref(), Some("sk-1"));
        assert_eq!(read(file, "MISTRAL_API_KEY").as_deref(), Some("abc="));
        assert_eq!(read(file, "GROQ_API_KEY"), None);
        assert_eq!(read(file, "VIDE"), None);
    }

    #[test]
    fn the_example_names_every_provider() {
        // Git checks it out with CRLF on Windows (core.autocrlf).
        let example = include_str!("../.env.example").replace("\r\n", "\n");
        for provider in &crate::cloud::PROVIDERS {
            assert!(example.contains(&format!("\n{}=\n", provider.variable)), "{}", provider.id);
        }
    }

    #[test]
    fn a_key_is_kept_replaced_and_erased() {
        let provider = format!("test-{}", std::process::id());
        assert_eq!(saved(&provider), None);
        set(&provider, "première").unwrap();
        set(&provider, "clé-2").unwrap();
        assert_eq!(saved(&provider).as_deref(), Some("clé-2"));
        set(&provider, "").unwrap();
        assert_eq!(saved(&provider), None);
        set(&provider, "").unwrap();

        // Kept under the app's former name: it moves to the new one.
        put(&former_target(&provider), "ancienne").unwrap();
        assert_eq!(saved(&provider).as_deref(), Some("ancienne"));
        assert_eq!((kept(&former_target(&provider)), kept(&target(&provider)).as_deref()), (None, Some("ancienne")));
        set(&provider, "").unwrap();
    }
}
