//! The folder and the keys for real accounts. Keys live in the macOS Keychain.

use crate::store::Store;
use anyhow::{bail, Context, Result};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const SECURITY: &str = "/usr/bin/security";
const NOT_FOUND: i32 = 44;

pub fn dir() -> Result<PathBuf> {
    let home = std::env::var_os("HOME").context("HOME is not set")?;
    let dir = PathBuf::from(home).join("Library/Application Support/still");
    make_dir(&dir)?;
    Ok(dir)
}

pub fn make_dir(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// The encrypted message store that every bridge writes to.
pub fn open_store() -> Result<Store> {
    let path = dir()?.join("messages.db");
    let key = key("still.messages", !path.exists())?;
    let store = Store::open_encrypted(&path, &key)?;
    store.forget_expired()?;
    // Telegram is gone. This drops its chats, contacts, notes, and the ids that pointed at them.
    store.erase("!tg/", true)?;
    Ok(store)
}

/// 32 bytes as hex. A key is made only when there is no file yet that needs the old one.
pub fn key(service: &str, may_create: bool) -> Result<String> {
    if !cfg!(target_os = "macos") {
        bail!("real accounts need the macOS Keychain");
    }
    let found = Command::new(SECURITY).args(["find-generic-password", "-a", "still", "-s", service, "-w"]).output()?;
    if found.status.success() {
        let key = String::from_utf8(found.stdout)?.trim().to_string();
        if key.len() != 64 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
            bail!("the Keychain item {service} is not a still key");
        }
        return Ok(key);
    }
    if found.status.code() != Some(NOT_FOUND) {
        bail!("the Keychain refused {service}; unlock it and try again");
    }
    if !may_create {
        bail!("the Keychain item {service} is gone, so its saved data cannot be opened");
    }
    let mut bytes = [0u8; 32];
    fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    let key: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    // Through stdin, because arguments are visible to every process.
    let mut child = Command::new(SECURITY).arg("-i").stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    let mut stdin = child.stdin.take().context("security stdin")?;
    writeln!(stdin, "add-generic-password -a still -s {service} -w {key}")?;
    drop(stdin);
    child.wait()?;
    let check = Command::new(SECURITY).args(["find-generic-password", "-a", "still", "-s", service, "-w"]).output()?;
    if String::from_utf8_lossy(&check.stdout).trim() != key {
        bail!("the Keychain did not save {service}");
    }
    Ok(key)
}

/// Text from a stranger, without control or direction characters that could act on the terminal.
pub fn printable(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control() && !matches!(c, '\u{e000}'..='\u{e0ff}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .collect()
}

#[cfg(test)]
pub(crate) fn scratch(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("still-{name}-{}-{nanos}", std::process::id()));
    make_dir(&dir).unwrap();
    dir
}
