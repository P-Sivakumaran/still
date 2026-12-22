//! The folder and the keys for real accounts. Keys live in the macOS Keychain, or in the Windows
//! Credential Manager.

use crate::os;
use crate::store::Store;
use anyhow::{bail, Context, Result};
use std::fs;
use std::path::{Path, PathBuf};

pub fn dir() -> Result<PathBuf> {
    let dir = os::data_dir()?;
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
    if let Some(key) = os::saved_key(service)? {
        if key.len() != 64 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
            bail!("the {} item {service} is not a still key", crate::word!(keys));
        }
        return Ok(key);
    }
    if !may_create {
        bail!("the {} item {service} is gone, so its saved data cannot be opened", crate::word!(keys));
    }
    let mut bytes = [0u8; 32];
    os::random(&mut bytes)?;
    let key: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    os::save_key(service, &key)?;
    if os::saved_key(service)?.as_ref() != Some(&key) {
        bail!("the {} did not save {service}", crate::word!(keys));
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
