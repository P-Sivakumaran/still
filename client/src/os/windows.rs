//! Windows: Credential Manager, AppContainer, the clipboard, File Explorer, and Microsoft's emoji.

#[path = "windows/emoji.rs"]
mod emoji;
#[path = "windows/jail.rs"]
pub mod jail;

pub use emoji::draw_emoji;
pub use jail::caged;

use anyhow::{bail, Context, Result};
use std::fs::File;
use std::io::{Seek, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;
use windows::core::{w, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{ERROR_NOT_FOUND, HANDLE, HGLOBAL, HWND};
use windows::Win32::Security::Credentials::{CredFree, CredReadW, CredWriteW, CREDENTIALW, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC};
use windows::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_ALG_HANDLE, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK, SW_SHOWNORMAL};

const UNICODE_TEXT: u32 = 13;
/// The file goes when the last program that has it open is done with it, however that program ends.
const DELETE_ON_CLOSE: u32 = 0x0400_0000;

/// Where still keeps its files. Not the roaming folder, which a company can copy to a server.
pub fn data_dir() -> Result<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is not set")?;
    Ok(PathBuf::from(local).join("still"))
}

pub fn random(bytes: &mut [u8]) -> Result<()> {
    // SAFETY: the call writes only into `bytes`.
    unsafe { BCryptGenRandom(BCRYPT_ALG_HANDLE::default(), bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.ok().context("Windows gave no random bytes")
}

/// A key from Credential Manager, or none if it was never saved.
pub fn saved_key(name: &str) -> Result<Option<String>> {
    let mut found: *mut CREDENTIALW = std::ptr::null_mut();
    // SAFETY: Windows fills `found` with one credential, which is read before it is freed.
    unsafe {
        if let Err(err) = CredReadW(&HSTRING::from(name), CRED_TYPE_GENERIC, 0, &mut found) {
            if err.code() == ERROR_NOT_FOUND.to_hresult() {
                return Ok(None);
            }
            return Err(err).with_context(|| format!("Credential Manager refused {name}"));
        }
        let key = std::slice::from_raw_parts((*found).CredentialBlob, (*found).CredentialBlobSize as usize).to_vec();
        CredFree(found.cast());
        Ok(Some(String::from_utf8(key).with_context(|| format!("the saved key {name} is not a still key"))?))
    }
}

pub fn save_key(name: &str, key: &str) -> Result<()> {
    let (mut target, mut user, mut blob) = (wide(name), wide("still"), key.as_bytes().to_vec());
    let credential = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(target.as_mut_ptr()),
        UserName: PWSTR(user.as_mut_ptr()),
        CredentialBlobSize: blob.len() as u32,
        CredentialBlob: blob.as_mut_ptr(),
        // It stays on this PC. It is not copied to others by a company's network.
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        ..Default::default()
    };
    // SAFETY: every pointer in it outlives the call.
    unsafe { CredWriteW(&credential, 0) }.with_context(|| format!("Credential Manager did not save {name}"))
}

pub(super) fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// The clipboard, closed when this is dropped. One program has it at a time.
struct Clipboard;

impl Clipboard {
    fn open() -> Result<Self> {
        for _ in 0..20 {
            // SAFETY: no window owns it, which Windows allows.
            if unsafe { OpenClipboard(HWND::default()) }.is_ok() {
                return Ok(Self);
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        bail!("another program is using the clipboard")
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        // SAFETY: it was opened by this value.
        let _ = unsafe { CloseClipboard() };
    }
}

pub fn copy(text: &str) -> Result<()> {
    let text = wide(text);
    let _open = Clipboard::open()?;
    // SAFETY: the clipboard is open. The memory is as large as the text, and Windows owns it once it is set.
    unsafe {
        EmptyClipboard()?;
        if text.len() > 1 {
            let memory = GlobalAlloc(GMEM_MOVEABLE, text.len() * 2)?;
            let to = GlobalLock(memory).cast::<u16>();
            if to.is_null() {
                bail!("no room for the text");
            }
            to.copy_from_nonoverlapping(text.as_ptr(), text.len());
            let _ = GlobalUnlock(memory);
            SetClipboardData(UNICODE_TEXT, HANDLE(memory.0))?;
        }
    }
    Ok(())
}

pub fn pasted() -> Result<String> {
    let _open = Clipboard::open()?;
    // SAFETY: the clipboard stays open while its memory is read, and no more is read than it holds.
    unsafe {
        // Nothing there, or a picture.
        let Ok(found) = GetClipboardData(UNICODE_TEXT) else { return Ok(String::new()) };
        let memory = HGLOBAL(found.0);
        let from = GlobalLock(memory).cast::<u16>();
        if from.is_null() {
            return Ok(String::new());
        }
        let text = std::slice::from_raw_parts(from, GlobalSize(memory) / 2);
        let text = String::from_utf16_lossy(text.split(|unit| *unit == 0).next().unwrap_or_default());
        let _ = GlobalUnlock(memory);
        Ok(text.replace("\r\n", "\n"))
    }
}

/// Opens a web address, or a picture still made, in the program the person uses for it.
pub fn open(what: &str) -> Result<()> {
    // SAFETY: the texts outlive the call.
    let done = unsafe { ShellExecuteW(HWND::default(), w!("open"), &HSTRING::from(what), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
    if done.0 as usize <= 32 {
        bail!("it did not open");
    }
    Ok(())
}

/// Opens a place on openstreetmap.org, because Windows has no map program of its own any more.
pub fn open_place(lat: f64, lon: f64) -> Result<()> {
    open(&format!("https://www.openstreetmap.org/?mlat={lat:.6}&mlon={lon:.6}#map=17/{lat:.6}/{lon:.6}")).context("the browser did not open")
}

/// Where saved files go. People move this folder to another drive.
pub fn downloads() -> Option<PathBuf> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{FOLDERID_Downloads, SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    // SAFETY: the text is read before it is freed.
    unsafe {
        let path = SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, HANDLE::default()).ok()?;
        let text = path.to_string().ok();
        CoTaskMemFree(Some(path.0.cast()));
        text.map(PathBuf::from)
    }
}

/// Shows a file in File Explorer. It is not opened.
pub fn show(path: &Path) {
    // Explorer reads its own quotes, so they are not added for it.
    let _ = Command::new(windows_folder().join("explorer.exe")).raw_arg(format!("/select,\"{}\"", path.display())).status();
}

pub(super) fn windows_folder() -> PathBuf {
    std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from)
}

/// Tells Windows a file came from the internet, so it checks a program before it runs. This is the
/// mark browsers leave.
pub fn mark_from_outside(path: &Path) -> Result<()> {
    std::fs::write(mark(path), "[ZoneTransfer]\r\nZoneId=3\r\n").context("Windows would not mark the file as downloaded")
}

fn mark(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(":Zone.Identifier");
    PathBuf::from(name)
}

#[cfg(test)]
pub fn is_marked(path: &Path) -> bool {
    std::fs::read_to_string(mark(path)).is_ok_and(|mark| mark.contains("ZoneId=3"))
}

/// Some names mean a device, and some files act as soon as File Explorer shows their folder.
pub fn harmless(name: String) -> String {
    let lower = name.to_ascii_lowercase();
    let stem = lower.split('.').next().unwrap_or("").trim_end();
    let numbered = |device: &str| stem.strip_prefix(device).is_some_and(|rest| rest.chars().count() == 1);
    let name = if matches!(stem, "con" | "prn" | "aux" | "nul") || numbered("com") || numbered("lpt") { format!("file {name}") } else { name };
    let kind = lower.rsplit_once('.').map_or("", |(_, kind)| kind);
    let acts = ["lnk", "scf", "url", "library-ms", "searchconnector-ms", "search-ms", "theme", "themepack", "local", "ini"];
    if acts.contains(&kind) { format!("{name}.download") } else { name }
}

/// Says something when there is no terminal to say it in.
pub fn alert(text: &str) {
    // SAFETY: the texts outlive the call.
    unsafe { MessageBoxW(HWND::default(), &HSTRING::from(text), w!("still"), MB_OK | MB_ICONERROR) };
}

/// Whether this is the copy of still that has no terminal, the one the Start menu opens.
pub fn in_app() -> bool {
    std::env::current_exe().is_ok_and(|exe| exe.file_stem().is_some_and(|name| name.eq_ignore_ascii_case("still-app")))
}

/// What the sign-in window needs while it is open.
pub fn sign_in_folder() -> Result<PathBuf> {
    Ok(data_dir()?.join("sign-in"))
}

/// Deletes that. The browser's programs take a moment to end, and hold it until they do.
pub fn forget_sign_in() {
    std::thread::spawn(|| {
        let Ok(folder) = sign_in_folder() else { return };
        for _ in 0..50 {
            if !folder.exists() || std::fs::remove_dir_all(&folder).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    });
}

/// Gets the newest version and puts it in place. With the number of the app that asks, that one is replaced and opened again.
pub fn updater(app: Option<u32>) -> Result<Command> {
    let script = std::env::current_exe()?.with_file_name("install.ps1");
    if !script.is_file() {
        bail!("this copy was not installed. scripts/install.ps1 in the checkout installs it");
    }
    let shell = windows_folder().join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    // One that asks from a window shows none of its own.
    let mut command = if app.is_some() { super::quiet(shell) } else { Command::new(shell) };
    command.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"]).arg(script).arg("-Update");
    if let Some(app) = app {
        command.arg("-App").arg(app.to_string());
    }
    Ok(command)
}

/// A screen without its taskbar, in pixels.
pub fn free_screen(monitor: isize) -> Option<crate::place::Place> {
    use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITORINFO};
    let mut about = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: Windows fills `about`, whose size it is told.
    unsafe { GetMonitorInfoW(HMONITOR(monitor as *mut _), &mut about) }.as_bool().then(|| {
        let free = about.rcWork;
        crate::place::Place { x: free.left, y: free.top, w: free.right - free.left, h: free.bottom - free.top }
    })
}

/// Puts a number on a window's taskbar button, or takes it away.
pub fn count_on_taskbar(window: isize, unread: i64, words: &str) {
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    use windows::Win32::UI::Shell::{ITaskbarList3, TaskbarList};
    use windows::Win32::UI::WindowsAndMessaging::{CreateIconFromResourceEx, DestroyIcon, HICON, LR_DEFAULTCOLOR};
    let mut png = std::io::Cursor::new(Vec::new());
    if number(unread).write_to(&mut png, image::ImageFormat::Png).is_err() {
        return;
    }
    // SAFETY: the window's thread calls this, winit already set up COM there, and the taskbar keeps a copy of the icon.
    unsafe {
        let Ok(taskbar) = CoCreateInstance::<_, ITaskbarList3>(&TaskbarList, None, CLSCTX_INPROC_SERVER) else { return };
        let icon = if unread > 0 { CreateIconFromResourceEx(png.get_ref(), true, 0x0003_0000, 0, 0, LR_DEFAULTCOLOR).unwrap_or_default() } else { HICON::default() };
        let _ = taskbar.HrInit();
        let _ = taskbar.SetOverlayIcon(HWND(window as *mut _), icon, &HSTRING::from(words));
        if !icon.is_invalid() {
            let _ = DestroyIcon(icon);
        }
    }
}

/// Two digits at most, in still's own letters.
fn number(unread: i64) -> image::RgbaImage {
    let text = unread.clamp(0, 99).to_string();
    let glyphs: Vec<_> = text.chars().filter_map(unifont::get_glyph).collect();
    let left = (16 - glyphs.len() * 8) / 2;
    image::RgbaImage::from_fn(16, 16, |x, y| {
        let at = (x as usize).checked_sub(left);
        let ink = at.is_some_and(|at| glyphs.get(at / 8).is_some_and(|glyph| glyph.get_pixel(at % 8, y as usize)));
        image::Rgba(if ink { [16, 14, 10, 255] } else { [255, 200, 80, 255] })
    })
}

/// The helper that draws maps. It needs the network, and nothing else.
pub fn map_helper(exe: &Path) -> Result<Command> {
    caged(&super::Cage { name: "map", program: exe, partner: None, folder: None, online: true, blind: false }, &["--helper".into(), "map".into()])
}

/// A file with these bytes that deletes itself when the last program using it ends, even after a crash.
pub fn nameless(prefix: &str, bytes: &[u8]) -> Result<File> {
    let mut name = [0; 8];
    random(&mut name)?;
    let name = name.iter().fold(prefix.to_string(), |name, byte| format!("{name}-{byte:02x}"));
    let mut options = std::fs::OpenOptions::new();
    // Nothing else may open it meanwhile.
    options.read(true).write(true).create_new(true).share_mode(0).custom_flags(DELETE_ON_CLOSE);
    let mut file = options.open(std::env::temp_dir().join(name))?;
    file.write_all(bytes)?;
    file.rewind()?;
    Ok(file)
}

/// Where Windows' own installer puts programs. A program opened before an install still has the old PATH.
pub fn tool_folders() -> Vec<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|local| PathBuf::from(local).join(r"Microsoft\WinGet\Links")).into_iter().collect()
}

/// Chocolatey and Scoop put a small program in front that starts the real one. The sandbox lets
/// only one program run, so it has to be the real one.
pub fn real_tool(path: PathBuf, name: &str) -> PathBuf {
    let file = format!("{name}.exe");
    if let Some(real) = std::fs::read_to_string(path.with_extension("shim")).ok().and_then(|shim| shim_path(&shim))
        && real.is_file()
    {
        return real;
    }
    let packages = path.parent().filter(|folder| folder.ends_with("bin")).and_then(Path::parent).map(|home| home.join("lib"));
    let mut folders: Vec<PathBuf> = packages
        .and_then(|lib| std::fs::read_dir(lib).ok())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().to_ascii_lowercase().starts_with("ffmpeg"))
        .map(|entry| entry.path().join("tools"))
        .collect();
    // Two folders down at most: `tools\ffmpeg\bin`.
    for _ in 0..3 {
        if let Some(real) = folders.iter().map(|folder| folder.join(&file)).find(|path| path.is_file()) {
            return real;
        }
        folders = folders.iter().filter_map(|folder| std::fs::read_dir(folder).ok()).flatten().flatten().map(|entry| entry.path()).filter(|path| path.is_dir()).collect();
    }
    path
}

fn shim_path(shim: &str) -> Option<PathBuf> {
    let line = shim.lines().find_map(|line| line.trim().strip_prefix("path"))?;
    Some(PathBuf::from(line.trim_start().strip_prefix('=')?.trim().trim_matches('"')))
}

pub const NO_MICROPHONE: &str = "still cannot record. Check Microphone in Settings, Privacy & security";

/// What ffmpeg needs to hear the microphone. It has to be named, so ffmpeg is asked what there is,
/// and the one that Windows uses by default is taken.
pub fn microphone(ffmpeg: &Path) -> Result<Vec<String>> {
    let listed = super::quiet(ffmpeg)
        .args(["-hide_banner", "-list_devices", "true", "-f", "dshow", "-i", "dummy"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .output()?;
    let name = pick_microphone(&String::from_utf8_lossy(&listed.stderr), default_microphone().as_deref()).context("still found no microphone")?;
    Ok(["-f", "dshow", "-i", &format!("audio={name}")].map(str::to_string).to_vec())
}

/// The number of the microphone Windows uses by default.
fn default_microphone() -> Option<String> {
    use windows::Win32::Media::Audio::{eCapture, eConsole, IMMDeviceEnumerator, MMDeviceEnumerator};
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_APARTMENTTHREADED};
    // SAFETY: used on this thread only, and the text is read before it is freed.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let name = devices.GetDefaultAudioEndpoint(eCapture, eConsole).ok()?.GetId().ok()?;
        let text = name.to_string().ok();
        CoTaskMemFree(Some(name.0.cast()));
        // `{0.0.1.00000000}.{the number}`
        Some(text?.rsplit_once('.')?.1.to_string())
    }
}

/// ffmpeg prints a name, and then another one that has no letters it could trip over. That one ends in the device's number.
fn pick_microphone(listed: &str, wanted: Option<&str>) -> Option<String> {
    let quoted = |line: &str| Some(line.split_once('"')?.1.rsplit_once('"')?.0.to_string());
    let mut lines = listed.lines().peekable();
    let mut found = Vec::new();
    while let Some(line) = lines.next() {
        if line.trim_end().ends_with("(audio)")
            && let Some(name) = quoted(line)
        {
            found.push(lines.next_if(|next| next.contains("Alternative name")).and_then(quoted).unwrap_or(name));
        }
    }
    let wanted = wanted.map(str::to_ascii_lowercase);
    let at = wanted.and_then(|wanted| found.iter().position(|name| name.to_ascii_lowercase().contains(&wanted))).unwrap_or(0);
    (at < found.len()).then(|| found.swap_remove(at))
}

/// Set while still is in the tray, and rung by a second copy.
const OPEN: PCWSTR = w!("Local\\still-app");
static BELL: std::sync::OnceLock<isize> = std::sync::OnceLock::new();

/// Whether still is already in the tray. That one is asked to show itself, because two would share one login.
pub fn already_open() -> bool {
    use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows::Win32::System::Threading::{CreateEventW, SetEvent};
    // SAFETY: the name is a constant, and the handle stays open until this process ends.
    unsafe {
        let Ok(bell) = CreateEventW(None, false, false, OPEN) else { return false };
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = SetEvent(bell);
            return true;
        }
        let _ = BELL.set(bell.0 as isize);
    }
    false
}

/// Calls `show` each time someone opens still again.
pub fn when_opened_again(show: impl Fn() + Send + 'static) {
    use windows::Win32::System::Threading::{WaitForSingleObject, INFINITE};
    let Some(bell) = BELL.get().copied() else { return };
    std::thread::spawn(move || {
        loop {
            // SAFETY: the handle is never closed.
            if unsafe { WaitForSingleObject(HANDLE(bell as *mut _), INFINITE) }.0 != 0 {
                return;
            }
            show();
        }
    });
}

/// How `end_recording` reaches ffmpeg.
pub fn recording_input() -> Stdio {
    Stdio::piped()
}

/// Tells ffmpeg to end a recording, and to finish its file. Windows has no signal for that, but `q` works.
pub fn end_recording(child: &mut Child) {
    if let Some(input) = &mut child.stdin {
        let _ = input.write_all(b"q\n");
        let _ = input.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_kept_and_found_again() {
        let name = format!("still.test.{}", std::process::id());
        assert_eq!(saved_key(&name).unwrap(), None);
        save_key(&name, "ab12").unwrap();
        assert_eq!(saved_key(&name).unwrap().as_deref(), Some("ab12"));
        // SAFETY: the name outlives the call.
        unsafe { windows::Win32::Security::Credentials::CredDeleteW(&HSTRING::from(name.as_str()), CRED_TYPE_GENERIC, 0) }.unwrap();
        assert_eq!(saved_key(&name).unwrap(), None);
    }

    #[test]
    fn a_strangers_file_cannot_act_by_its_name() {
        let named = |name: &str| harmless(name.to_string());
        assert_eq!((named("a.pdf").as_str(), named("CON").as_str(), named("com1.txt").as_str()), ("a.pdf", "file CON", "file com1.txt"));
        assert_eq!((named("x.LNK").as_str(), named("desktop.ini").as_str()), ("x.LNK.download", "desktop.ini.download"));
        assert_eq!((named("contract.txt").as_str(), named("com.txt").as_str()), ("contract.txt", "com.txt"));
    }

    #[test]
    fn a_nameless_file_is_gone_once_it_is_closed() {
        let before = || std::fs::read_dir(std::env::temp_dir()).unwrap().flatten().filter(|entry| entry.file_name().to_string_lossy().starts_with("still-gone-")).count();
        let file = nameless("still-gone", b"secret").unwrap();
        assert_eq!(before(), 1);
        drop(file);
        assert_eq!(before(), 0);
    }

    #[test]
    fn the_microphone_is_found_in_what_ffmpeg_prints() {
        let listed = "[dshow @ 1] \"OBS Camera\" (video)\n[dshow @ 1]   Alternative name \"@device_sw_1\"\n\
            [dshow @ 1] \"Microphone (USB \"Pro\")\" (audio)\n[dshow @ 1]   Alternative name \"@device_cm_{33D9A762}\\wave_{A}\"\n\
            [dshow @ 1] \"Headset\" (audio)\n[dshow @ 1]   Alternative name \"@device_cm_{33D9A762}\\wave_{B}\"\ndummy: Immediate exit requested";
        assert_eq!(pick_microphone(listed, None).unwrap(), r"@device_cm_{33D9A762}\wave_{A}");
        assert_eq!(pick_microphone(listed, Some("{b}")).unwrap(), r"@device_cm_{33D9A762}\wave_{B}");
        assert_eq!(pick_microphone(listed, Some("{gone}")).unwrap(), r"@device_cm_{33D9A762}\wave_{A}");
        assert_eq!(pick_microphone("[dshow @ 1] \"Mic\" (audio)", None).unwrap(), "Mic");
        assert_eq!(pick_microphone("[dshow @ 1] \"OBS Camera\" (video)", None), None);
    }

    #[test]
    fn scoop_says_where_the_real_program_is() {
        assert_eq!(shim_path("path = \"C:\\a b\\ffmpeg.exe\"\r\nargs = x"), Some(PathBuf::from(r"C:\a b\ffmpeg.exe")));
    }
}
