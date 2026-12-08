//! A voice note is recorded here, and a voice note, song, or video is played here.
//! The file stays private. It is not saved to Downloads and nothing else is asked to open it.

use anyhow::{bail, Context, Result};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub struct Speaker {
    held: bool,
    live: bool,
    last: Option<Vec<u8>>,
    child: Option<std::process::Child>,
    path: Option<PathBuf>,
}

impl Speaker {
    pub fn new() -> Self {
        Self { held: false, live: false, last: None, child: None, path: None }
    }

    /// Tests keep the bytes and start no program.
    pub fn hold(&mut self) {
        self.held = true;
    }

    pub fn held(&self) -> bool {
        self.held
    }

    pub fn last(&self) -> Option<&[u8]> {
        self.last.as_deref()
    }

    pub fn playing(&self) -> bool {
        self.live
    }

    /// Plays the sound. A video's picture is in the chat.
    pub fn play(&mut self, bytes: &[u8]) -> Result<()> {
        self.stop();
        if bytes.is_empty() {
            bail!("there was nothing to play");
        }
        self.last = Some(bytes.to_vec());
        self.live = true;
        if self.held {
            return Ok(());
        }
        let started = tool("ffplay", "still cannot play this here").and_then(|bin| self.run(&bin, bytes));
        if started.is_err() {
            // Nothing of the message may stay on disk.
            self.stop();
        }
        started
    }

    fn run(&mut self, bin: &Path, bytes: &[u8]) -> Result<()> {
        let path = self.path.insert(private_file("still-sound")?);
        fs::write(&*path, bytes)?;
        let child = Command::new(bin).args(["-autoexit", "-loglevel", "error", "-nodisp", "-vn"]).arg(&*path).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        self.child = Some(child.context("still cannot play this here")?);
        Ok(())
    }

    /// Whether the sound ended by itself since the last call. Its file goes too.
    pub fn finished(&mut self) -> bool {
        let ended = self.child.as_mut().is_some_and(|child| matches!(child.try_wait(), Ok(Some(_))));
        if ended {
            // Its process number may already be another program's, so it is not killed.
            self.child = None;
            self.stop();
        }
        ended
    }

    pub fn stop(&mut self) {
        self.live = false;
        if let Some(mut child) = self.child.take() {
            let _ = Command::new("/bin/kill").args(["-KILL", &child.id().to_string()]).status();
            let _ = child.wait();
        }
        if let Some(path) = self.path.take() {
            let _ = fs::remove_file(path);
        }
    }
}

impl Drop for Speaker {
    fn drop(&mut self) {
        self.stop();
    }
}

pub struct Recording {
    child: Option<std::process::Child>,
    path: PathBuf,
    started: Instant,
}

impl Recording {
    pub fn start() -> Result<Self> {
        Self::from(&["-f", "avfoundation", "-i", ":0"])
    }

    /// Records from an ffmpeg input. Tests use one that is not the microphone.
    fn from(input: &[&str]) -> Result<Self> {
        let bin = tool("ffmpeg", "still needs ffmpeg to record")?;
        let path = private_file("still-voice")?;
        let child = Command::new(bin)
            .args(["-hide_banner", "-loglevel", "error"])
            .args(input)
            // The file has no extension, so the format is named here.
            .args(["-t", "180", "-ac", "1", "-ar", "16000", "-c:a", "libopus", "-b:a", "24k", "-f", "ogg", "-y"])
            .arg(&path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("still cannot record on this Mac");
        let mut recording = Self { child: None, path, started: Instant::now() };
        let child = recording.child.insert(child?);
        // A refused microphone ends ffmpeg at once. Saying so beats an empty note later.
        std::thread::sleep(Duration::from_millis(300));
        if child.try_wait()?.is_some_and(|status| !status.success()) {
            bail!("still cannot record. Check Microphone in System Settings, Privacy");
        }
        Ok(recording)
    }

    pub fn stop(mut self) -> Result<(Vec<u8>, u32)> {
        let mut child = self.child.take().context("the recording already ended")?;
        let _ = Command::new("/bin/kill").args(["-INT", &child.id().to_string()]).status();
        let waited = Instant::now();
        loop {
            if child.try_wait()?.is_some() {
                break;
            }
            if waited.elapsed() > Duration::from_secs(2) {
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let bytes = fs::read(&self.path).context("the recording was empty")?;
        if bytes.is_empty() {
            bail!("the recording was empty");
        }
        let seconds = self.started.elapsed().as_secs().clamp(1, 180) as u32;
        Ok((bytes, seconds))
    }
}

impl Drop for Recording {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = Command::new("/bin/kill").args(["-KILL", &child.id().to_string()]).status();
            let _ = child.wait();
        }
        let _ = fs::remove_file(&self.path);
    }
}

pub(crate) fn private_file(prefix: &str) -> Result<PathBuf> {
    let name = format!("{prefix}-{}-{}", std::process::id(), SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
    let path = std::env::temp_dir().join(name);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(&path)?.write_all(&[])?;
    Ok(path)
}

pub(crate) fn tool(name: &str, missing: &str) -> Result<PathBuf> {
    for dir in ["/opt/homebrew/bin", "/usr/local/bin"] {
        let path = Path::new(dir).join(name);
        if path.is_file() {
            return Ok(path);
        }
    }
    if Command::new(name).arg("-version").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|status| status.success()) {
        return Ok(PathBuf::from(name));
    }
    bail!("{missing}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_played_file_never_stays_on_disk() {
        let mut speaker = Speaker::new();
        assert!(speaker.run(Path::new("/no/such/player"), b"secret").is_err());
        let path = speaker.path.clone().expect("a failed start still knows its file");
        speaker.stop();
        assert!(!path.exists());
        speaker.run(Path::new("/usr/bin/true"), b"secret").unwrap();
        let (path, began) = (speaker.path.clone().unwrap(), Instant::now());
        while !speaker.finished() {
            assert!(began.elapsed() < Duration::from_secs(10));
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!path.exists() && !speaker.playing());
    }

    #[test]
    fn a_voice_note_is_recorded_as_ogg() {
        if tool("ffmpeg", "").is_err() {
            return;
        }
        let recording = Recording::from(&["-re", "-f", "lavfi", "-i", "sine"]).unwrap();
        std::thread::sleep(Duration::from_millis(700));
        let (bytes, _) = recording.stop().unwrap();
        assert!(bytes.starts_with(b"OggS"));
        assert!(Recording::from(&["-f", "lavfi", "-i", "no-such-source"]).is_err(), "a recording that cannot start says so");
    }
}
