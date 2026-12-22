//! macOS: the Keychain, `sandbox-exec`, the clipboard, Finder, and Apple's emoji.

use super::{Cage, Emoji};
use anyhow::{bail, Context, Result};
use std::ffi::OsString;
use std::fs::File;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

const SECURITY: &str = "/usr/bin/security";
const NOT_FOUND: i32 = 44;
pub const BRIDGE: &str = include_str!("mac/bridge.sb");
pub const SIMPLEX: &str = include_str!("mac/simplex.sb");
pub const SEALED: &str = include_str!("mac/sealed.sb");

/// Where still keeps its files.
pub fn data_dir() -> Result<PathBuf> {
    let home = std::env::var_os("HOME").context("HOME is not set")?;
    Ok(PathBuf::from(home).join("Library/Application Support/still"))
}

pub fn random(bytes: &mut [u8]) -> Result<()> {
    Ok(File::open("/dev/urandom")?.read_exact(bytes)?)
}

/// A key from the Keychain, or none if it was never saved.
pub fn saved_key(name: &str) -> Result<Option<String>> {
    let found = Command::new(SECURITY).args(["find-generic-password", "-a", "still", "-s", name, "-w"]).output()?;
    if found.status.code() == Some(NOT_FOUND) {
        return Ok(None);
    }
    if !found.status.success() {
        bail!("the Keychain refused {name}; unlock it and try again");
    }
    Ok(Some(String::from_utf8(found.stdout)?.trim().to_string()))
}

pub fn save_key(name: &str, key: &str) -> Result<()> {
    // Through stdin, because arguments are visible to every process.
    let mut child = Command::new(SECURITY).arg("-i").stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    let mut stdin = child.stdin.take().context("security stdin")?;
    writeln!(stdin, "add-generic-password -a still -s {name} -w {key}")?;
    drop(stdin);
    child.wait()?;
    Ok(())
}

pub fn copy(text: &str) -> Result<()> {
    let mut child = Command::new("/usr/bin/pbcopy").env("LC_CTYPE", "UTF-8").stdin(Stdio::piped()).spawn()?;
    child.stdin.take().context("pbcopy")?.write_all(text.as_bytes())?;
    child.wait()?;
    Ok(())
}

pub fn pasted() -> Result<String> {
    let out = Command::new("/usr/bin/pbpaste").env("LC_CTYPE", "UTF-8").output()?;
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Opens a web address, or a picture still made, in the program the person uses for it.
pub fn open(what: &str) -> Result<()> {
    if !Command::new("/usr/bin/open").arg("--").arg(what).status()?.success() {
        bail!("it did not open");
    }
    Ok(())
}

/// Opens a place in the Maps app.
pub fn open_place(lat: f64, lon: f64) -> Result<()> {
    let at = format!("{lat:.6},{lon:.6}");
    if !Command::new("/usr/bin/open").arg(format!("maps://?ll={at}&q={at}")).status()?.success() {
        bail!("Maps did not open");
    }
    Ok(())
}

/// Where saved files go, if it is not the usual place.
pub fn downloads() -> Option<PathBuf> {
    None
}

/// Shows a file in Finder. It is not opened.
pub fn show(path: &Path) {
    let _ = Command::new("/usr/bin/open").arg("-R").arg(path).status();
}

/// Tells macOS a file came from outside, so it checks a program before it runs.
pub fn mark_from_outside(path: &Path) -> Result<()> {
    let mark = Command::new("/usr/bin/xattr").args(["-w", "com.apple.quarantine", "0083;00000000;still;"]).arg(path).status();
    if !mark.is_ok_and(|status| status.success()) {
        bail!("macOS would not mark the file as downloaded");
    }
    Ok(())
}

#[cfg(test)]
pub fn is_marked(path: &Path) -> bool {
    let mark = Command::new("/usr/bin/xattr").args(["-p", "com.apple.quarantine"]).arg(path).output().unwrap();
    String::from_utf8_lossy(&mark.stdout).contains("still")
}

/// Any name is fine on a Mac.
pub fn harmless(name: String) -> String {
    name
}

/// Says something when there is no terminal to say it in.
pub fn alert(text: &str) {
    // The text is an argument, so it cannot become script.
    let script = ["-e", "on run argv", "-e", "display alert \"still\" message (item 1 of argv)", "-e", "end run"];
    let _ = Command::new("/usr/bin/osascript").args(script).arg(text).status();
}

/// Whether this was started as Still.app rather than from a terminal.
pub fn in_app() -> bool {
    std::env::current_exe().is_ok_and(|exe| exe.to_string_lossy().contains(".app/Contents/MacOS/"))
}

/// The program in macOS's sandbox, with an empty environment.
pub fn caged(cage: &Cage, args: &[OsString]) -> Result<Command> {
    let mut command = Command::new("/usr/bin/sandbox-exec");
    command.args(["-D", &format!("EXE={}", cage.program.display())]);
    if let Some(folder) = cage.folder {
        command.args(["-D", &format!("DIR={}", folder.canonicalize()?.display())]);
    }
    if let Some(partner) = cage.partner {
        command.args(["-D", &format!("CHAT={}", partner.display())]);
    }
    let rules = match (cage.online, cage.partner) {
        (false, _) => SEALED,
        (true, None) => BRIDGE,
        (true, Some(_)) => SIMPLEX,
    };
    command.arg("-p").arg(rules).arg(cage.program).args(args).env_clear().current_dir("/");
    Ok(command)
}

/// WebKit keeps nothing on disk for a window like this one.
pub fn forget_sign_in() {}

/// Builds and installs the newest version. With the number of the app that asks, that one is replaced and opened again.
pub fn updater(app: Option<u32>) -> Result<Command> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().context("the checkout has no parent")?;
    let script = root.join("scripts/update-app.sh");
    if !script.is_file() {
        bail!("update script is not in {}", script.display());
    }
    let mut command = Command::new(script);
    if let Some(app) = app {
        command.arg("--apply").arg(app.to_string());
    }
    Ok(command)
}

/// The helper that draws maps. MapKit doesn't work in the sandbox, so this is only a process of its own.
pub fn map_helper(exe: &Path) -> Result<Command> {
    let mut command = Command::new(exe);
    command.args(["--helper", "map"]);
    Ok(command)
}

/// A file with these bytes that already has no name, so nothing is left behind, even after a crash.
pub fn nameless(prefix: &str, bytes: &[u8]) -> Result<File> {
    let path = crate::voice::private_file(prefix)?;
    let file = std::fs::OpenOptions::new().read(true).write(true).open(&path);
    std::fs::remove_file(&path)?;
    let mut file = file?;
    file.write_all(bytes)?;
    file.rewind()?;
    Ok(file)
}

/// Where Homebrew puts programs. An app isn't told the person's own PATH.
pub fn tool_folders() -> Vec<PathBuf> {
    ["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from).to_vec()
}

pub fn real_tool(path: PathBuf, _: &str) -> PathBuf {
    path
}

/// What ffmpeg needs to hear the microphone.
pub fn microphone(_: &Path) -> Result<Vec<String>> {
    Ok(["-f", "avfoundation", "-i", ":0"].map(str::to_string).to_vec())
}

pub const NO_MICROPHONE: &str = "still cannot record. Check Microphone in System Settings, Privacy";

/// How `end_recording` reaches ffmpeg.
pub fn recording_input() -> Stdio {
    Stdio::null()
}

/// Tells ffmpeg to end a recording, and to finish its file.
pub fn end_recording(child: &mut Child) {
    let _ = Command::new("/bin/kill").args(["-INT", &child.id().to_string()]).status();
}

pub fn draw_emoji(symbol: &str) -> Option<Emoji> {
    use objc2_core_foundation::{CFAttributedString, CFDictionary, CFString, CFType};
    use objc2_core_graphics::{CGBitmapContextCreate, CGColorSpace, CGContext, CGImageAlphaInfo};
    use objc2_core_text::{kCTFontAttributeName, CTFont, CTLine};
    let mut pixels: Emoji = [[0; 4]; 256];
    // SAFETY: the bitmap is 16 rows of 64 bytes, which is what `pixels` holds, and it outlives the context.
    unsafe {
        let font = CTFont::with_name(&CFString::from_static_str("Apple Color Emoji"), 13.0, std::ptr::null());
        let font: &CFType = font.as_ref();
        let attributes = CFDictionary::<CFString, CFType>::from_slices(&[kCTFontAttributeName], &[font]);
        let text = CFAttributedString::new(None, Some(&CFString::from_str(symbol)), Some(attributes.as_opaque()))?;
        let line = CTLine::with_attributed_string(&text);
        let space = CGColorSpace::new_device_rgb()?;
        let context =
            CGBitmapContextCreate(pixels.as_mut_ptr().cast(), 16, 16, 8, 64, Some(&space), CGImageAlphaInfo::PremultipliedLast.0)?;
        CGContext::set_text_position(Some(&context), 0.0, 2.5);
        line.draw(&context);
    }
    pixels.iter().any(|pixel| pixel[3] > 0).then_some(pixels)
}
