//! Starts a bridge, gives it its key over a pipe, and saves what it says.

use crate::helper::SignIn;
use crate::login;
use crate::private;
use crate::store::Store;
use anyhow::{bail, Context, Result};
use base64::Engine;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const SANDBOX: &str = include_str!("whatsapp.sb");
const SIMPLEX: &str = include_str!("simplex.sb");
/// Silence that means a sync has nothing more.
const SYNC_QUIET: Duration = Duration::from_secs(5);
/// A phone can pause for minutes between pieces of history after linking.
const HISTORY_QUIET: Duration = Duration::from_secs(300);
/// Silence after the phone says history is complete, for the small pieces that follow.
const HISTORY_TAIL: Duration = Duration::from_secs(60);
/// How often a long wait says it is still waiting.
const HEARTBEAT: Duration = Duration::from_secs(15);
const MAX_LINE: u64 = 64 * 1024 * 1024;

/// A network with a bridge of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Net {
    WhatsApp,
    Instagram,
    Messenger,
    Signal,
    SimpleX,
}

impl Net {
    pub const ALL: [Net; Net::COUNT] = [Net::WhatsApp, Net::Instagram, Net::Messenger, Net::Signal, Net::SimpleX];
    /// How many networks still knows. Everything sized by network uses it.
    pub const COUNT: usize = 5;

    /// The network a number key picks in a list of accounts, counting from 1.
    pub fn numbered(key: char) -> Option<Net> {
        let n = key.to_digit(10)? as usize;
        Net::ALL.get(n.checked_sub(1)?).copied()
    }

    /// The sandbox its bridge runs in. SimpleX may also start the chat program, on localhost, and that program may connect out on port 443.
    fn sandbox(self) -> &'static str {
        match self {
            Net::SimpleX => SIMPLEX,
            _ => SANDBOX,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Net::WhatsApp => "WhatsApp",
            Net::Instagram => "Instagram",
            Net::Messenger => "Messenger",
            Net::Signal => "Signal",
            Net::SimpleX => "SimpleX",
        }
    }

    /// The name of its folder, its Keychain item, its program, and its flag.
    pub fn slug(self) -> &'static str {
        match self {
            Net::WhatsApp => "whatsapp",
            Net::Instagram => "instagram",
            Net::Messenger => "messenger",
            Net::Signal => "signal",
            Net::SimpleX => "simplex",
        }
    }

    /// Whether a chat, message, or person id belongs to this network.
    pub fn owns(self, id: &str) -> bool {
        id.get(1..).is_some_and(|id| id.starts_with(self.prefix()))
    }

    pub(crate) fn prefix(self) -> &'static str {
        match self {
            Net::WhatsApp => "wa/",
            Net::Instagram => "ig/",
            Net::Messenger => "fb/",
            Net::Signal => "sg/",
            Net::SimpleX => "sx/",
        }
    }

    /// The mark on its chats in the list. WhatsApp is the plain case.
    pub fn tag(self) -> &'static str {
        match self {
            Net::WhatsApp => "",
            Net::Instagram => "ig ",
            Net::Messenger => "fb ",
            Net::Signal => "sg ",
            Net::SimpleX => "sx ",
        }
    }

    /// Two letters for the list, including WhatsApp.
    pub fn mark(self) -> &'static str {
        match self {
            Net::WhatsApp => "wa",
            Net::Instagram => "ig",
            Net::Messenger => "fb",
            Net::Signal => "sg",
            Net::SimpleX => "sx",
        }
    }

    /// Whether it is linked with a login copied from the browser, not with a code.
    pub fn copies_login(self) -> bool {
        matches!(self, Net::Instagram | Net::Messenger)
    }

    /// Whether its session file goes once it is unlinked. WhatsApp keeps its file, and starts every time.
    pub fn forgets_file(self) -> bool {
        self != Net::WhatsApp
    }

    /// Whether this Mac has a session file for it.
    pub fn has_session(self) -> bool {
        private::dir().is_ok_and(|dir| dir.join(self.slug()).join("session.db").exists())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Link,
    Sync,
    Unlink,
}

impl Mode {
    pub fn parse(text: &str) -> Result<Self> {
        match text {
            "link" => Ok(Mode::Link),
            "sync" => Ok(Mode::Sync),
            "unlink" => Ok(Mode::Unlink),
            other => bail!("use link, sync, or unlink, not {other}"),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Mode::Link => "link",
            Mode::Sync => "sync",
            Mode::Unlink => "unlink",
        }
    }

}

/// What the bridge is doing, for a person to read.
pub enum Note {
    /// What was read, by number, and whether WhatsApp was told.
    Read(u64, bool),
    Text(String),
    Online(bool),
    /// A photo that was asked for, by event id, or why there is none.
    Photo(String, std::result::Result<Photo, String>),
    /// Any other attachment that was asked for.
    File(String, std::result::Result<Vec<u8>, String>),
    /// A message was sent, or why not, by the number it was sent with.
    Sent(u64, Option<String>, Option<String>),
    /// The code to scan, as lines of half blocks.
    Code(Vec<String>),
    /// The bridge is waiting for a login, with the browser name the sign-in window should use.
    Login(Option<String>),
    /// Messenger is waiting for the secure-storage PIN. The digits are not in this note.
    Pin,
    Linked,
    /// The network has to be linked before anything else.
    Unlinked,
}

/// What the app wants from the bridge.
pub enum Ask {
    Photo(String),
    File(String),
    /// A message the person confirmed.
    Send(Value),
    /// What the person read, when they chose to tell WhatsApp.
    Read(Value),
    /// A person whose picture and about line to look up, with the picture id still has.
    Face(Value),
    /// A login the person copied.
    Login(Value),
    /// Six digits, typed once. Not saved.
    Pin(String),
    /// End the connection.
    Stop,
}

/// A full-size photo. It lives in memory only, unless the person saves it.
pub struct Photo {
    pub image: image::RgbImage,
    /// The file as it was sent.
    pub bytes: Vec<u8>,
}

/// What `converse` waits for.
enum Event {
    Line(Vec<u8>),
    /// The bridge closed its output.
    End,
    Ask(Ask),
}

/// Runs the bridge until it has caught up. Returns how many events were new.
pub fn run(net: Net, mode: Mode) -> Result<usize> {
    let dir = folder(net)?;
    let Some(_only) = only_one(&dir)? else {
        bail!("still is already connected in another window; close it first");
    };
    let mut store = private::open_store()?;
    let (ask, asks) = mpsc::channel();
    let saved = converse(net, sandboxed(net, mode, &dir)?, &session_key(net, &dir)?, Some(SYNC_QUIET), &mut store, Some(asks), &mut |note| {
        match note {
            Note::Text(text) => println!("{text}"),
            Note::Login(agent) => {
                println!("{} does not allow unofficial apps, and it can lock or ban an account that uses one.\n", net.name());
                if net == Net::Messenger {
                    println!("{}\n", login::ENCRYPTED.join("\n"));
                }
                println!("Sign in to the window that opens. It closes by itself.");
                let login = SignIn::open(net, agent.as_deref()).ok().and_then(|window| window.poll(Duration::from_secs(14 * 60)).flatten());
                if let Some(login) = login {
                    let _ = ask.send(Ask::Login(login));
                    return;
                }
                println!("No login came from a window. This way works too:\n");
                login::steps(net).iter().for_each(|line| println!("{line}"));
                loop {
                    let mut line = String::new();
                    if !std::io::stdin().read_line(&mut line).is_ok_and(|read| read > 0) {
                        let _ = ask.send(Ask::Stop);
                        break;
                    }
                    match login::from_clipboard(net) {
                        Ok(login) => {
                            let _ = ask.send(Ask::Login(login));
                            break;
                        }
                        Err(err) => println!("{err}, then press enter. Control-C stops."),
                    }
                }
            }
            Note::Pin if mode != Mode::Link => println!("Encrypted history is not open. Open still to type the PIN."),
            Note::Pin => {
                println!("Messenger can open encrypted history with your six-digit PIN.");
                println!("A wrong PIN spends one try. At none left, reset it on a phone that already has the chats.");
                println!("Leave the line empty to skip. The PIN is not saved.");
                // Messages keep arriving meanwhile, and the bridge ends if they are not saved.
                let ask = ask.clone();
                std::thread::spawn(move || {
                    let mut line = String::new();
                    let _ = std::io::stdin().read_line(&mut line);
                    ask.send(Ask::Pin(line.trim().to_string()))
                });
            }
            Note::Code(code) => {
                let how = match net {
                    Net::Signal => "On your phone: Signal, Settings, Linked devices, Link a new device",
                    Net::SimpleX => "The other person scans this in SimpleX",
                    _ => "On your phone: WhatsApp, Settings, Linked devices, Link a device",
                };
                println!("\n{how}.\n");
                // Black on white whatever the terminal theme.
                code.iter().for_each(|line| println!("\x1b[38;2;0;0;0;48;2;255;255;255m{line}\x1b[0m"));
            }
            _ => {}
        }
    })?;
    if mode == Mode::Link && net != Net::Signal && net != Net::SimpleX {
        store.mark_all_seen(&format!("!{}", net.prefix()))?;
    }
    if mode == Mode::Unlink && net.forgets_file() {
        std::fs::remove_file(dir.join("session.db"))?;
    }
    if mode == Mode::Unlink && net.copies_login() {
        println!("Also remove it at {}: Settings, Accounts Center, Password and security, Where you're logged in.", if net == Net::Messenger { "Facebook" } else { net.name() });
    }
    Ok(saved)
}

/// Keeps the bridge connected until it fails. Messages go to the store, notes go to the screen.
/// With `Mode::Link` it shows a code, or asks for a login, first.
pub fn stay(net: Net, mode: Mode, asks: mpsc::Receiver<Ask>, say: &mut dyn FnMut(Note)) -> Result<()> {
    let dir = folder(net)?;
    if mode == Mode::Sync && !dir.join("session.db").exists() {
        say(Note::Unlinked);
        bail!("{} is not linked", net.name());
    }
    let Some(_only) = only_one(&dir)? else {
        say(Note::Text("live in another window".to_string()));
        return Ok(());
    };
    let mut store = private::open_store()?;
    let mut unlinked = false;
    let end = converse(net, sandboxed(net, mode, &dir)?, &session_key(net, &dir)?, None, &mut store, Some(asks), &mut |note| {
        unlinked |= matches!(note, Note::Unlinked);
        say(note);
    });
    if unlinked && net.forgets_file() {
        // Nothing is left in it, and without it still stops asking at every start.
        std::fs::remove_file(dir.join("session.db"))?;
    }
    end.map(|_| ())
}

fn folder(net: Net) -> Result<PathBuf> {
    let dir = private::dir()?.join(net.slug());
    private::make_dir(&dir)?;
    Ok(dir)
}

fn session_key(net: Net, dir: &Path) -> Result<String> {
    private::key(&format!("still.{}", net.slug()), !dir.join("session.db").exists())
}

/// WhatsApp disconnects the older of two connections with one link, so only one may exist.
fn only_one(dir: &Path) -> Result<Option<File>> {
    let file = File::create(dir.join("lock"))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(err)) => Err(err.into()),
    }
}

/// The bridge next to this program, inside the sandbox, with an empty environment.
fn sandboxed(net: Net, mode: Mode, dir: &Path) -> Result<Command> {
    if !cfg!(target_os = "macos") {
        bail!("the bridges are built for macOS, where still can sandbox them");
    }
    let exe = std::env::current_exe()?.canonicalize()?.with_file_name(format!("still-{}", net.slug()));
    if !exe.exists() {
        bail!("{} is missing; run scripts/build-bridge.sh", exe.display());
    }
    let dir = dir.canonicalize()?;
    let mut command = Command::new("/usr/bin/sandbox-exec");
    command.args(["-D", &format!("EXE={}", exe.display()), "-D", &format!("DIR={}", dir.display())]);
    if net == Net::SimpleX {
        let chat = exe.with_file_name("simplex-chat");
        if !chat.exists() {
            bail!("{} is missing; run scripts/build-bridge.sh", chat.display());
        }
        command.args(["-D", &format!("CHAT={}", chat.display())]);
    }
    command.arg("-p").arg(net.sandbox()).arg(&exe).arg(mode.as_str()).arg(&dir).env_clear().current_dir("/");
    Ok(command)
}

struct Stop(Child);

impl Drop for Stop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// `quiet` is the silence that ends a sync. With none, it runs until the bridge stops.
/// The bridge has no key for media that came with history. The phone sends that part of
/// the chat again, keys and all, when asked about the next message. Once per chat per run.
fn ask_again(net: Net, store: &Store, input: &mut impl Write, asked: &mut HashSet<String>, message: &Value) -> Result<String> {
    let said = private::printable(message["error"].as_str().unwrap_or("No file came"));
    let id = message["id"].as_str().unwrap_or("");
    if net != Net::WhatsApp || !said.starts_with("still has no key") {
        return Ok(said);
    }
    let Some((room, next, ts, mine)) = store.after(id)? else { return Ok(said) };
    let Some(next) = next.rsplit('/').next().filter(|next| !next.is_empty()) else { return Ok(said) };
    if asked.insert(room.clone()) {
        writeln!(input, "resend {}", json!({"chat": room, "id": next, "ts": ts, "from_me": mine}))?;
    }
    Ok("asked your phone to send this again. try again in a minute".to_string())
}

pub(crate) fn converse(
    net: Net,
    mut command: Command,
    key: &str,
    quiet: Option<Duration>,
    store: &mut Store,
    asks: Option<mpsc::Receiver<Ask>>,
    say: &mut dyn FnMut(Note),
) -> Result<usize> {
    // The picture of a link code is a secret. It goes when this connection ends.
    struct ClearLinkCode;
    impl Drop for ClearLinkCode {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(std::env::temp_dir().join("still-link-code.png"));
        }
    }
    let _clear_link_code = ClearLinkCode;
    let name = net.name();
    let child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn();
    let mut child = Stop(child.with_context(|| format!("start the {name} bridge"))?);
    let mut input = child.0.stdin.take().context("bridge stdin")?;
    let output = child.0.stdout.take().context("bridge stdout")?;
    writeln!(input, "{key}").with_context(|| format!("the {name} bridge closed early"))?;
    let (sender, lines) = mpsc::sync_channel(4);
    if let Some(asks) = asks {
        let sender = sender.clone();
        std::thread::spawn(move || asks.into_iter().try_for_each(|ask| sender.send(Event::Ask(ask))));
    }
    std::thread::spawn(move || {
        let mut output = BufReader::new(output);
        loop {
            let mut line = Vec::new();
            match output.by_ref().take(MAX_LINE).read_until(b'\n', &mut line) {
                Ok(n) if n > 0 && line.ends_with(b"\n") && sender.send(Event::Line(line)).is_ok() => {}
                _ => return drop(sender.send(Event::End)),
            }
        }
    });
    let mut saved = 0;
    let mut asked_again = HashSet::new();
    let mut settled = None;
    let mut linking = false;
    let mut silent = Duration::ZERO;
    let mut complete: Option<Instant> = None;
    // A command that links waits for the PIN, and then for the history it opens.
    let (mut asking, mut opening) = (false, false);
    loop {
        // Until the bridge says it is linked or caught up, it may be waiting for a scan or the network.
        let patience = match quiet {
            Some(_) if asking => Duration::MAX,
            Some(_) if opening => HISTORY_QUIET,
            Some(_) => settled.unwrap_or(Duration::from_secs(200)),
            None => Duration::MAX,
        };
        let line = match lines.recv_timeout(patience.saturating_sub(silent).min(HEARTBEAT)) {
            Ok(Event::Line(line)) => line,
            Ok(Event::Ask(ask)) => {
                // One line, one word: an id from a stranger cannot become a second command.
                let clean = |id: &str| id.starts_with('$') && net.owns(id) && id.bytes().all(|b| b.is_ascii_graphic());
                match ask {
                    Ask::Photo(id) if clean(&id) => writeln!(input, "photo {id}")?,
                    Ask::File(id) if clean(&id) => writeln!(input, "file {id}")?,
                    Ask::Photo(id) => say(Note::Photo(id, Err("This photo cannot be opened".to_string()))),
                    Ask::File(id) => say(Note::File(id, Err("This cannot be opened".to_string()))),
                    // JSON escapes line breaks, so this is one line too.
                    Ask::Login(login) => writeln!(input, "login {login}")?,
                    Ask::Pin(pin) => {
                        (asking, silent) = (false, Duration::ZERO);
                        opening = pin.len() == 6 && pin.bytes().all(|byte| byte.is_ascii_digit());
                        if opening {
                            writeln!(input, "pin {pin}")?;
                        }
                    }
                    Ask::Stop => return Ok(saved),
                    Ask::Send(message) => writeln!(input, "send {message}")?,
                    Ask::Read(read) if net == Net::WhatsApp => writeln!(input, "read {read}")?,
                    Ask::Read(_) => {}
                    Ask::Face(face) if net == Net::WhatsApp => writeln!(input, "face {face}")?,
                    Ask::Face(_) => {}
                }
                continue;
            }
            Ok(Event::End) => bail!("the {name} bridge stopped"),
            Err(mpsc::RecvTimeoutError::Timeout) if silent.saturating_add(HEARTBEAT) < patience => {
                silent += HEARTBEAT;
                if linking && quiet.is_some() && !asking {
                    let left = (patience - silent).as_secs();
                    say(Note::Text(format!("Waiting for more history. Finishes in {left} seconds if none comes.")));
                }
                continue;
            }
            Err(mpsc::RecvTimeoutError::Timeout) if settled.is_some() => return Ok(saved),
            Err(mpsc::RecvTimeoutError::Timeout) => bail!("{name} did not answer"),
            Err(mpsc::RecvTimeoutError::Disconnected) => bail!("the {name} bridge stopped"),
        };
        silent = Duration::ZERO;
        let message: Value = serde_json::from_slice(&line).with_context(|| format!("the {name} bridge sent something unreadable"))?;
        match message["type"].as_str().unwrap_or("") {
            "qr" => {
                let text = message["code"].as_str().context("empty code")?;
                // The block letters in a chat are not a code a phone can read. A picture is.
                if !cfg!(test) {
                    let path = std::env::temp_dir().join("still-link-code.png");
                    if save_link_qr(text, &path).is_ok() {
                        let _ = Command::new("/usr/bin/open").arg(&path).status();
                        println!("A picture of the code is open.");
                    }
                }
                say(Note::Code(qr(text)?));
            }
            "login" => say(Note::Login(message["agent"].as_str().and_then(crate::login::agent))),
            "pin" => {
                asking = linking && quiet.is_some();
                say(Note::Pin);
            }
            "linked" => {
                linking = true;
                say(Note::Linked);
                if net == Net::SimpleX {
                    settled = Some(SYNC_QUIET);
                    say(Note::Text("Linked. Messages that arrive while still is open are saved. No read receipts.".to_string()));
                } else if net == Net::Signal {
                    settled = Some(SYNC_QUIET);
                    say(Note::Text("Linked. Messages that arrive while still is open are saved. Older ones stay on your phone.".to_string()));
                } else {
                    settled = Some(HISTORY_QUIET);
                    say(Note::Text("Linked. Saving your recent chats, which can take several minutes.".to_string()));
                    if net == Net::WhatsApp {
                        say(Note::Text("Keep WhatsApp open on your phone and leave this running.".to_string()));
                    }
                }
            }
            "history" if message["backup"] == true => {
                opening = false;
                say(Note::Text(private::printable(message["text"].as_str().unwrap_or(""))));
            }
            "history" if message["failed"] == true => {
                say(Note::Text(message["text"].as_str().unwrap_or("One piece of history failed. The next sync asks again.").to_string()));
            }
            "history" => {
                say(Note::Text(format!("history {}%, {saved} saved", message["progress"].as_u64().unwrap_or(0))));
                if message["done"] == true {
                    complete = Some(Instant::now());
                    settled = if linking { Some(if net == Net::WhatsApp { HISTORY_TAIL } else { SYNC_QUIET }) } else { quiet };
                }
            }
            "status" => say(Note::Online(message["online"] == true)),
            // Something worth knowing that does not stop the bridge.
            "notice" => say(Note::Text(private::printable(message["text"].as_str().unwrap_or("")))),
            "caught_up" if !linking => settled = quiet,
            "caught_up" => {}
            "photo" => {
                let photo = match message["data"].as_str() {
                    Some(data) => open_photo(data).map_err(|_| "This photo is not a picture still can read".to_string()),
                    None => Err(ask_again(net, store, &mut input, &mut asked_again, &message)?),
                };
                say(Note::Photo(message["id"].as_str().unwrap_or("").to_string(), photo));
            }
            "file" => {
                let file = match message["data"].as_str() {
                    Some(data) => base64::engine::general_purpose::STANDARD.decode(data).map_err(|_| "The file is damaged".to_string()),
                    None => Err(ask_again(net, store, &mut input, &mut asked_again, &message)?),
                };
                say(Note::File(message["id"].as_str().unwrap_or("").to_string(), file));
            }
            "read" => say(Note::Read(message["n"].as_u64().unwrap_or(0), message["done"] == true)),
            "sent" => say(Note::Sent(
                message["n"].as_u64().unwrap_or(0),
                message["error"].as_str().map(private::printable),
                message["room"].as_str().map(private::printable),
            )),
            "unlinked" => {
                // `stay` deletes a copied login when it hears this.
                say(Note::Unlinked);
                say(Note::Text("Unlinked. Saved messages stay on this Mac.".to_string()));
                return Ok(saved);
            }
            "batch" => {
                saved += store.import_bridge(&message)?;
                // History from linking is old, so it is not unread. Signal sends no old history:
                // a message that arrives while the code is on screen is new, and stays unread.
                if linking && net != Net::Signal && net != Net::SimpleX && complete.is_none_or(|done| done.elapsed() < HISTORY_TAIL) {
                    store.mark_all_seen(&format!("!{}", net.prefix()))?;
                }
                // Only now may the bridge tell WhatsApp these arrived.
                writeln!(input, "ack {}", message["n"].as_u64().context("batch number")?)?;
            }
            "error" if message["unlinked"] == true => {
                say(Note::Unlinked);
                bail!("{name} is not linked; use --{} link", net.slug());
            }
            "error" => bail!("{}", private::printable(message["text"].as_str().unwrap_or("bridge error"))),
            other => bail!("unknown bridge message {}", private::printable(other)),
        }
    }
}

fn open_photo(data: &str) -> Result<Photo> {
    let bytes = base64::engine::general_purpose::STANDARD.decode(data)?;
    Ok(Photo { image: crate::preview::decode_photo(&bytes)?, bytes })
}

/// A black-and-white picture of a link code, large enough to scan from the screen.
fn save_link_qr(text: &str, path: &Path) -> Result<()> {
    let code = qrcode::QrCode::with_error_correction_level(text, qrcode::EcLevel::L)
        .map_err(|err| anyhow::anyhow!("qr code: {err}"))?;
    let modules = code.width() as u32;
    let scale = 16u32;
    let quiet = 4u32;
    let side = (modules + quiet * 2) * scale;
    let mut img = image::RgbImage::from_pixel(side, side, image::Rgb([255, 255, 255]));
    for y in 0..modules {
        for x in 0..modules {
            if code[(x as usize, y as usize)] != qrcode::Color::Dark {
                continue;
            }
            let x0 = (x + quiet) * scale;
            let y0 = (y + quiet) * scale;
            for dy in 0..scale {
                for dx in 0..scale {
                    img.put_pixel(x0 + dx, y0 + dy, image::Rgb([0, 0, 0]));
                }
            }
        }
    }
    img.save(path)?;
    Ok(())
}

/// Two modules per cell, with a quiet border. It has to be shown black on white.
pub(crate) fn qr(text: &str) -> Result<Vec<String>> {
    let code = qrcode::QrCode::with_error_correction_level(text, qrcode::EcLevel::L)
        .map_err(|err| anyhow::anyhow!("qr code: {err}"))?;
    let width = code.width() as i32;
    let dark = |x: i32, y: i32| {
        x >= 0 && y >= 0 && x < width && y < width && code[(x as usize, y as usize)] == qrcode::Color::Dark
    };
    let mut out = Vec::new();
    for y in (-2..width + 2).step_by(2) {
        let mut line = String::new();
        for x in -2..width + 2 {
            line.push(match (dark(x, y), dark(x, y + 1)) {
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
                (false, false) => ' ',
            });
        }
        out.push(line);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake(script: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", script]);
        command
    }

    #[test]
    fn a_batch_is_acked_after_it_is_saved_and_the_key_arrives_on_stdin() {
        let dir = private::scratch("converse");
        let mut store = Store::open_encrypted(&dir.join("m.db"), &"ab".repeat(32)).unwrap();
        let script = r#"read key; [ "$key" = k1 ] || exit 1
            echo '{"type":"batch","n":7,"rooms":{"!wa/1":"Ann"},"events":[{"event_id":"$a","room_id":"!wa/1","sender":"@wa/1","type":"m.room.message","origin_server_ts":1,"content":{"msgtype":"m.text","body":"hi"}}]}'
            read ack; [ "$ack" = "ack 7" ] && echo '{"type":"caught_up"}'; sleep 5"#;
        let saved = converse(Net::WhatsApp, fake(script), "k1", Some(Duration::from_millis(50)), &mut store, None, &mut |_| {}).unwrap();
        assert_eq!(saved, 1);
        assert_eq!(store.chats().unwrap()[0].name, "Ann");
        let err = converse(Net::WhatsApp, fake(r#"read k; printf '{"type":"error","text":"bad\\u001b[2J"}\n'"#), "k", Some(Duration::ZERO), &mut store, None, &mut |_| {});
        assert_eq!(err.unwrap_err().to_string(), "bad[2J");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_link_code_is_a_png() {
        let path = std::env::temp_dir().join("still-link-code-test.png");
        save_link_qr("sgnl://linkdevice?uuid=test", &path).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert!(bytes.starts_with(b"\x89PNG"), "not a png");
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_signal_message_during_link_stays_unread() {
        let mut store = Store::in_memory().unwrap();
        let script = r#"read key
            echo '{"type":"linked"}'
            echo '{"type":"batch","n":1,"events":[{"event_id":"$sg/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee/1","room_id":"!sg/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee","sender":"@sg/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee","type":"m.room.message","origin_server_ts":1,"content":{"msgtype":"m.text","body":"hi"}}]}'
            read ack; [ "$ack" = "ack 1" ] || exit 1
            echo '{"type":"caught_up"}'
            sleep 30"#;
        converse(Net::Signal, fake(script), "k", Some(Duration::from_millis(50)), &mut store, None, &mut |_| {}).unwrap();
        let chats = store.summaries().unwrap();
        assert_eq!(chats.len(), 1);
        assert_eq!(chats[0].unread, 1, "a message that arrives while linking is new");
    }

    #[test]
    fn number_keys_pick_only_networks_that_exist() {
        assert_eq!(Net::numbered('1'), Some(Net::WhatsApp));
        assert_eq!(Net::numbered(char::from_digit(Net::COUNT as u32, 10).unwrap()), Net::ALL.last().copied());
        for key in ['0', '9', 'a', char::from_digit(Net::COUNT as u32 + 1, 10).unwrap()] {
            assert_eq!(Net::numbered(key), None, "{key}");
        }
        let built = include_str!("../../scripts/nets.sh").lines().find_map(|line| line.strip_prefix("NETS=\"")?.strip_suffix('"')).unwrap();
        assert_eq!(built.split(' ').collect::<Vec<_>>(), Net::ALL.map(Net::slug), "scripts/nets.sh builds every network and no other");
        for (n, net) in Net::ALL.into_iter().enumerate() {
            assert_eq!(net as usize, n, "links are indexed by network");
            assert!(Net::ALL.iter().filter(|other| other.prefix() == net.prefix() || other.slug() == net.slug()).count() == 1);
        }
    }

    #[test]
    fn a_notice_is_shown_and_the_bridge_carries_on() {
        let mut store = Store::in_memory().unwrap();
        let script = r#"read key
            printf '{"type":"notice","text":"Encrypted chats are off\u001b[2J"}\n'
            echo '{"type":"login","agent":"Mozilla/5.0 (X11; Linux x86_64) Chrome/157"}'
            echo '{"type":"login","agent":"bad agent"}'
            echo '{"type":"batch","n":1,"rooms":{"!fb/1":"Ann"},"events":[]}'
            read ack; [ "$ack" = "ack 1" ] && echo '{"type":"caught_up"}'; sleep 5"#;
        let (mut texts, mut agents) = (Vec::new(), Vec::new());
        converse(Net::Messenger, fake(script), "k", Some(Duration::from_millis(50)), &mut store, None, &mut |note| match note {
            Note::Text(text) => texts.push(text),
            Note::Login(agent) => agents.push(agent),
            _ => {}
        })
        .unwrap();
        assert_eq!(agents, [Some("Mozilla/5.0 (X11; Linux x86_64) Chrome/157".to_string()), None]);
        assert!(texts.iter().any(|text| text == "Encrypted chats are off[2J"), "{texts:?}");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_sandbox_keeps_the_bridge_in_its_own_folder() {
        let dir = private::scratch("sandbox").canonicalize().unwrap();
        let inside = dir.join("in");
        std::fs::create_dir(&inside).unwrap();
        std::fs::write(dir.join("secret"), "x").unwrap();
        std::fs::write(inside.join("own"), "x").unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port().to_string();
        let run = |exe: &str, args: &[&str]| {
            Command::new("/usr/bin/sandbox-exec")
                .args(["-D", &format!("EXE={exe}"), "-D", &format!("DIR={}", inside.display()), "-p", SANDBOX, exe])
                .args(args)
                .output()
                .unwrap()
                .status
                .success()
        };
        assert!(run("/bin/cat", &[inside.join("own").to_str().unwrap()]), "its own file must be readable");
        assert!(!run("/bin/cat", &[dir.join("secret").to_str().unwrap()]), "another file was readable");
        assert!(!run("/usr/bin/env", &["/bin/ls"]), "another program started");
        assert!(!run("/usr/bin/nc", &["-z", "-w", "1", "127.0.0.1", &port]), "a port other than 443 was reachable");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_simplex_sandbox_allows_that_program_localhost_and_port_443() {
        let dir = private::scratch("simplex-sandbox").canonicalize().unwrap();
        struct Clean(PathBuf);
        impl Drop for Clean {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _clean = Clean(dir.clone());
        let inside = dir.join("in");
        std::fs::create_dir(&inside).unwrap();
        std::fs::write(dir.join("secret"), "x").unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port().to_string();
        let run = |exe: &str, chat: &str, program: &str, args: &[&str]| {
            Command::new("/usr/bin/sandbox-exec")
                .args(["-D", &format!("EXE={exe}"), "-D", &format!("CHAT={chat}"), "-D", &format!("DIR={}", inside.display()), "-p", SIMPLEX, program])
                .args(args)
                .output()
                .unwrap()
                .status
                .success()
        };
        assert!(run("/usr/bin/nc", "/bin/echo", "/usr/bin/nc", &["-z", "-w", "1", "127.0.0.1", &port]), "localhost must be reachable");
        drop(listener);
        assert!(run("/bin/echo", "/bin/echo", "/bin/echo", &["ok"]), "the chat program must be allowed to start");
        assert!(!run("/bin/echo", "/bin/echo", "/bin/ls", &[]), "another program started");
        let remote = |port: &str| {
            Command::new("/usr/bin/sandbox-exec")
                .args(["-D", "EXE=/usr/bin/nc", "-D", "CHAT=/bin/echo", "-D", &format!("DIR={}", inside.display()), "-p", SIMPLEX, "/usr/bin/nc", "-z", "-v", "-w", "2", "1.1.1.1", port])
                .output()
                .unwrap()
        };
        let allowed = remote("443");
        assert!(allowed.status.success(), "port 443 must be reachable: {}", String::from_utf8_lossy(&allowed.stderr));
        let denied = remote("80");
        let denied_out = format!("{}{}", String::from_utf8_lossy(&denied.stdout), String::from_utf8_lossy(&denied.stderr));
        assert!(
            !denied.status.success() && denied_out.contains("Operation not permitted"),
            "a remote port other than 443 was reachable: status {} {denied_out:?}",
            denied.status
        );
        assert!(!run("/bin/cat", "/bin/echo", "/bin/cat", &[dir.join("secret").to_str().unwrap()]), "another file was readable");
    }

    /// Needs the program itself, so the workflow runs this where it is built.
    #[cfg(target_os = "macos")]
    #[test]
    fn simplex_chat_listens_inside_its_sandbox() {
        let dir = private::scratch("simplex-chat").canonicalize().unwrap();
        let inside = dir.join("inside");
        std::fs::create_dir(&inside).unwrap();
        let chat = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/simplex/bin/simplex-chat");
        assert!(chat.exists(), "run scripts/build-simplex.sh");
        let listen = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let sport = listen.local_addr().unwrap().port().to_string();
        drop(listen);
        let err_path = inside.join("err");
        let err_file = File::create(&err_path).unwrap();
        let chat_s = chat.display().to_string();
        let db = inside.join("chat");
        let mut child = Command::new("/usr/bin/sandbox-exec")
            .args(["-D", &format!("EXE={chat_s}"), "-D", &format!("CHAT={chat_s}"), "-D", &format!("DIR={}", inside.display()), "-p", SIMPLEX])
            .arg(&chat)
            .args([
                "--database",
                db.to_str().unwrap(),
                "--chat-server-port",
                &sport,
                "--mute",
                "--yes-migrate",
                "--disable-backup",
                "--temp-folder",
                inside.to_str().unwrap(),
                "--files-folder",
                inside.to_str().unwrap(),
                "--user-display-name",
                "still",
            ])
            .env_clear()
            .env("HOME", &inside)
            .env("TMPDIR", &inside)
            .current_dir(&inside)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::from(err_file))
            .spawn()
            .unwrap();
        // The key of its database, then the password of its socket. See scripts/simplex-chat.patch.
        child.stdin.take().unwrap().write_all(format!("{}\n{}\n", "ab".repeat(32), "cd".repeat(32)).as_bytes()).unwrap();
        let addr: std::net::SocketAddr = format!("127.0.0.1:{sport}").parse().unwrap();
        let up = (0..90).any(|_| {
            std::thread::sleep(Duration::from_millis(500));
            std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_ok()
        });
        let _ = child.kill();
        let _ = child.wait();
        if !up {
            let logged = std::fs::read_to_string(&err_path).unwrap_or_default();
            let tail = logged.chars().rev().take(800).collect::<String>().chars().rev().collect::<String>();
            panic!("simplex-chat did not listen on localhost inside the sandbox\n{tail}");
        }
        assert!(!std::fs::read(inside.join("chat_chat.db")).unwrap().starts_with(b"SQLite format 3"), "its file is not encrypted");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn media_with_no_key_asks_the_phone_for_that_part_of_the_chat_once() {
        let mut store = Store::in_memory().unwrap();
        let event = |id: &str, sender: &str, ts: i64| json!({"type": "m.room.message", "event_id": id, "room_id": "!wa/1@s.whatsapp.net", "sender": sender, "origin_server_ts": ts, "content": {"msgtype": "m.text", "body": "x"}});
        let events = [event("$wa/1@s.whatsapp.net/OLD", "@wa/1@s.whatsapp.net", 1000), event("$wa/1@s.whatsapp.net/NEXT", "@wa/9@s.whatsapp.net", 2000)];
        store.import_bridge(&json!({"events": events, "me": "@wa/9@s.whatsapp.net"})).unwrap();
        let no_key = json!({"type": "photo", "id": "$wa/1@s.whatsapp.net/OLD", "error": "still has no key for this one. Open it on your phone"});
        let (mut input, mut asked) = (Vec::new(), HashSet::new());
        let said = ask_again(Net::WhatsApp, &store, &mut input, &mut asked, &no_key).unwrap();
        assert!(said.starts_with("asked your phone"), "{said}");
        let line = String::from_utf8(input.clone()).unwrap();
        let sent: Value = serde_json::from_str(line.strip_prefix("resend ").unwrap().trim()).unwrap();
        assert_eq!(sent, json!({"chat": "!wa/1@s.whatsapp.net", "id": "NEXT", "ts": 2000, "from_me": true}));
        ask_again(Net::WhatsApp, &store, &mut input, &mut asked, &no_key).unwrap();
        assert_eq!(String::from_utf8(input.clone()).unwrap(), line, "once per chat");
        // The newest message has nothing after it to ask about.
        let newest = json!({"id": "$wa/1@s.whatsapp.net/NEXT", "error": "still has no key for this one. Open it on your phone"});
        assert!(ask_again(Net::WhatsApp, &store, &mut Vec::new(), &mut HashSet::new(), &newest).unwrap().starts_with("still has no key"));
        let gone = json!({"id": "$wa/1@s.whatsapp.net/OLD", "error": "WhatsApp no longer has this. Open it on your phone"});
        let mut quiet = Vec::new();
        assert!(ask_again(Net::WhatsApp, &store, &mut quiet, &mut HashSet::new(), &gone).unwrap().starts_with("WhatsApp no longer"));
        assert!(quiet.is_empty());
    }

}
