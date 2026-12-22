//! Everything else, such as Linux. The demo and saved timelines work there. Real accounts don't,
//! because nothing here keeps a key or holds a bridge.

use super::{Cage, Emoji};
use anyhow::{bail, Context, Result};
use std::ffi::OsString;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

const NEEDS: &str = "this needs macOS or Windows";

pub fn data_dir() -> Result<PathBuf> {
    let home = std::env::var_os("HOME").context("HOME is not set")?;
    Ok(PathBuf::from(home).join(".local/share/still"))
}

pub fn random(bytes: &mut [u8]) -> Result<()> {
    Ok(File::open("/dev/urandom")?.read_exact(bytes)?)
}

pub fn saved_key(_: &str) -> Result<Option<String>> {
    bail!("real accounts need the macOS Keychain or the Windows Credential Manager")
}

pub fn save_key(_: &str, _: &str) -> Result<()> {
    bail!(NEEDS)
}

pub fn copy(_: &str) -> Result<()> {
    bail!(NEEDS)
}

pub fn pasted() -> Result<String> {
    bail!(NEEDS)
}

pub fn open(_: &str) -> Result<()> {
    bail!(NEEDS)
}

pub fn open_place(_: f64, _: f64) -> Result<()> {
    bail!(NEEDS)
}

pub fn downloads() -> Option<PathBuf> {
    None
}

pub fn show(_: &Path) {}

pub fn mark_from_outside(_: &Path) -> Result<()> {
    Ok(())
}

#[cfg(test)]
pub fn is_marked(_: &Path) -> bool {
    true
}

pub fn harmless(name: String) -> String {
    name
}

pub fn alert(_: &str) {}

pub fn in_app() -> bool {
    false
}

pub fn caged(_: &Cage, _: &[OsString]) -> Result<Command> {
    bail!("still only runs this where it has a sandbox for it, on macOS and Windows")
}

pub fn forget_sign_in() {}

pub fn updater(_: Option<u32>) -> Result<Command> {
    bail!(NEEDS)
}

pub fn map_helper(_: &Path) -> Result<Command> {
    bail!(NEEDS)
}

pub fn nameless(_: &str, _: &[u8]) -> Result<File> {
    bail!(NEEDS)
}

pub fn tool_folders() -> Vec<PathBuf> {
    Vec::new()
}

pub fn real_tool(path: PathBuf, _: &str) -> PathBuf {
    path
}

pub fn microphone(_: &Path) -> Result<Vec<String>> {
    bail!(NEEDS)
}

pub const NO_MICROPHONE: &str = "still cannot record here";

pub fn recording_input() -> Stdio {
    Stdio::null()
}

pub fn end_recording(child: &mut Child) {
    let _ = child.kill();
}

pub fn draw_emoji(_: &str) -> Option<Emoji> {
    None
}
