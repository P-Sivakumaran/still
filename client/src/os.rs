//! What only the system can do. Each system has one file with the same functions in it, so a
//! change that needs the system has to be written, or refused, for every system still runs on.

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};

#[cfg(target_os = "macos")]
#[path = "os/mac.rs"]
mod system;
#[cfg(target_os = "windows")]
#[path = "os/windows.rs"]
mod system;
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
#[path = "os/other.rs"]
mod system;

pub use system::*;

/// What this system calls things, for words put together when still is built.
#[cfg(target_os = "macos")]
#[macro_export]
macro_rules! word {
    (computer) => { "Mac" };
    (tray) => { "menu bar" };
    (dock) => { "Dock" };
    (files) => { "Finder" };
    (keys) => { "Keychain" };
    (cmd) => { "cmd" };
    (atlas) => { "Apple" };
    (maps) => { "Maps" };
    (nudge) => { "the Dock icon bounces once" };
    (step) => { "alt" };
}
#[cfg(target_os = "windows")]
#[macro_export]
macro_rules! word {
    (computer) => { "PC" };
    (tray) => { "tray" };
    (dock) => { "taskbar" };
    (files) => { "File Explorer" };
    (keys) => { "Credential Manager" };
    (cmd) => { "ctrl" };
    (atlas) => { "OpenStreetMap" };
    (maps) => { "browser" };
    (nudge) => { "the taskbar button flashes once" };
    (step) => { "ctrl" };
}
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
#[macro_export]
macro_rules! word {
    (computer) => { "computer" };
    (tray) => { "tray" };
    (dock) => { "taskbar" };
    (files) => { "the file manager" };
    (keys) => { "key store" };
    (cmd) => { "cmd" };
    (atlas) => { "Apple" };
    (maps) => { "Maps" };
    (nudge) => { "a nudge shows once" };
    (step) => { "alt" };
}

/// 16 by 16 pixels, each red, green, blue, and how much of the pixel it covers. The color already carries that.
pub type Emoji = [[u8; 4]; 256];

/// What a program in the sandbox may do. Everything else is refused.
pub struct Cage<'a> {
    /// Each network has a name of its own, so one can't read what another keeps.
    pub name: &'a str,
    /// The one program that may run.
    pub program: &'a Path,
    /// Another one that it may start. Then both may also listen on this computer, for each other.
    pub partner: Option<&'a Path>,
    /// The one folder it may read and write.
    pub folder: Option<&'a Path>,
    pub online: bool,
    /// It can't see the screen or the clipboard, for a program that starts without them. On a Mac nothing in the sandbox can.
    pub blind: bool,
}

/// A process that ends when this is dropped.
pub struct Stop(pub Child);

impl Drop for Stop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A program still was built with, which sits next to it.
pub fn beside(name: &str) -> Result<PathBuf> {
    let exe = plain(std::env::current_exe()?.canonicalize()?).with_file_name(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    exe.exists().then_some(()).with_context(|| format!("{} is missing; run scripts/build-bridge.sh", exe.display()))?;
    Ok(exe)
}

/// A path other programs understand. Windows puts `\\?\` in front of a full path, and many don't know it.
pub fn plain(path: PathBuf) -> PathBuf {
    if !cfg!(target_os = "windows") {
        return path;
    }
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => path,
    }
}

/// Deletes a file a program that just ended may still hold for a moment, as Windows allows.
pub fn remove(path: &Path) -> std::io::Result<()> {
    for _ in 0..40 {
        match std::fs::remove_file(path) {
            Err(err) if cfg!(target_os = "windows") && err.kind() != std::io::ErrorKind::NotFound => std::thread::sleep(std::time::Duration::from_millis(50)),
            done => return done,
        }
    }
    std::fs::remove_file(path)
}

/// Finds a program still doesn't come with. Its real file, not a link to it, because that is what the sandbox lets run.
pub fn tool(name: &str) -> Option<PathBuf> {
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let on_path = std::env::var_os("PATH").map(|path| std::env::split_paths(&path).collect::<Vec<_>>()).unwrap_or_default();
    let found = tool_folders().into_iter().chain(on_path).filter(|folder| folder.is_absolute()).map(|folder| folder.join(&file)).find(|path| path.is_file())?;
    Some(real_tool(plain(found.canonicalize().ok()?), name))
}

/// A shell that plays a bridge in tests. On Windows it comes with Git.
#[cfg(test)]
pub fn sh(script: &str) -> Command {
    let mut command = if cfg!(target_os = "windows") {
        let git = std::path::Path::new(&std::env::var_os("ProgramFiles").unwrap()).join(r"Git\usr\bin");
        let mut command = quiet(git.join("sh.exe"));
        command.env("PATH", git);
        command
    } else {
        Command::new("/bin/sh")
    };
    command.args(["-c", script]);
    command
}

/// A program that shows no window of its own.
pub fn quiet(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new(program);
    #[cfg(target_os = "windows")]
    std::os::windows::process::CommandExt::creation_flags(&mut command, 0x0800_0000);
    command
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_os_files_name_a_systems_programs() {
        let mut folders = vec![PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src")];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() && !path.ends_with("os") {
                    folders.push(path);
                } else if path.extension().is_some_and(|kind| kind == "rs") && !path.ends_with("os.rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    let code = text.split("mod tests {").next().unwrap();
                    for name in ["\"/usr/bin", "\"/bin/", "sandbox-exec", ".exe\""] {
                        assert!(!code.contains(name), "{} has {name}, which belongs in os/", path.display());
                    }
                }
            }
        }
    }

    #[test]
    fn a_path_loses_the_prefix_only_windows_knows() {
        if cfg!(target_os = "windows") {
            assert_eq!(plain(PathBuf::from(r"\\?\C:\a b\c")), PathBuf::from(r"C:\a b\c"));
            assert_eq!(plain(PathBuf::from(r"\\?\UNC\host\c")), PathBuf::from(r"\\?\UNC\host\c"));
        } else {
            assert_eq!(plain(PathBuf::from("/a")), PathBuf::from("/a"));
        }
    }
}
