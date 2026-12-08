//! Files that leave or enter this Mac, always because someone asked.

use crate::preview;
use anyhow::{bail, Context, Result};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::DynamicImage;
use serde_json::{json, Value};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

const MOST: u64 = 30 * 1024 * 1024;

/// A file ready to send.
pub struct Outgoing {
    /// What the person is asked to confirm.
    pub label: String,
    pub body: Value,
}

/// Reads a file to send. A photo is made into a new JPEG, which drops where and when it was taken.
pub fn attach(path: &Path) -> Result<Outgoing> {
    let name = path.file_name().context("that is not a file")?.to_string_lossy().to_string();
    let about = fs::metadata(path).with_context(|| format!("there is no file {}", path.display()))?;
    if !about.is_file() {
        bail!("{name} is a folder");
    }
    if about.len() == 0 || about.len() > MOST {
        bail!("{name} is empty or over 30 MB");
    }
    let bytes = fs::read(path)?;
    let picture = matches!(image::guess_format(&bytes), Ok(image::ImageFormat::Jpeg | image::ImageFormat::Png));
    if picture && let Ok(photo) = preview::decode_photo(&bytes) {
        let photo = DynamicImage::from(photo);
        let photo = if photo.width() > 2048 || photo.height() > 2048 { photo.resize(2048, 2048, FilterType::Triangle) } else { photo };
        let jpeg = |image: &DynamicImage, quality| -> Result<String> {
            let mut out = Vec::new();
            image.write_with_encoder(JpegEncoder::new_with_quality(&mut out, quality))?;
            Ok(STANDARD.encode(out))
        };
        let body = json!({"name": "photo.jpg", "mime": "image/jpeg", "image": true, "w": photo.width(), "h": photo.height(),
            "thumb": jpeg(&photo.thumbnail(96, 96), 70)?, "data": jpeg(&photo, 88)?});
        return Ok(Outgoing { label: format!("photo {name}"), body });
    }
    let mime = if bytes.starts_with(b"%PDF") { "application/pdf" } else { "application/octet-stream" };
    let label = format!("file {name}, {} KB", bytes.len().div_ceil(1024));
    Ok(Outgoing { label, body: json!({"name": name, "mime": mime, "data": STANDARD.encode(bytes)}) })
}

/// A voice note. It is speech, not a file with a name.
pub fn voice(bytes: &[u8], seconds: u32) -> Result<Outgoing> {
    if bytes.is_empty() || seconds == 0 || bytes.len() as u64 > MOST {
        bail!("that recording is empty or over 30 MB");
    }
    Ok(Outgoing {
        label: format!("voice note, {seconds}s"),
        body: json!({"name": "voice.ogg", "mime": "audio/ogg; codecs=opus", "voice": true, "seconds": seconds, "data": STANDARD.encode(bytes)}),
    })
}

/// A path as a terminal pastes it when a file is dropped there: quoted, or with backslashes.
pub fn typed_path(text: &str) -> PathBuf {
    let text = text.trim();
    let bare = ['\'', '"'].iter().find_map(|quote| text.strip_prefix(*quote)?.strip_suffix(*quote));
    let mut path = String::new();
    let mut plain = bare.is_some();
    for c in bare.unwrap_or(text).chars() {
        if c == '\\' && !plain {
            plain = true;
            continue;
        }
        plain = bare.is_some();
        path.push(c);
    }
    match path.strip_prefix("~/") {
        Some(rest) => std::env::home_dir().unwrap_or_default().join(rest),
        None => PathBuf::from(path),
    }
}

pub fn downloads() -> PathBuf {
    std::env::home_dir().unwrap_or_default().join("Downloads")
}

/// Saves a stranger's file under a harmless name. An existing file is never replaced. macOS is
/// told it came from outside, so it checks a program before it runs. Nothing is opened.
pub fn keep(folder: &Path, wanted: &str, bytes: &[u8]) -> Result<PathBuf> {
    let clean: String = wanted.chars().filter(|c| c.is_alphanumeric() || " ._-()".contains(*c)).collect();
    let clean = clean.trim_matches(['.', ' ']);
    // The end is kept, because it says what kind of file this is.
    let clean: String = clean.chars().skip(clean.chars().count().saturating_sub(80)).collect();
    let clean = if clean.is_empty() { "file".to_string() } else { clean };
    for n in 0..1000 {
        let path = folder.join(if n == 0 { clean.clone() } else { format!("{n} {clean}") });
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let mut file = match options.open(&path) {
            Ok(file) => file,
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err.into()),
        };
        // Marked while still empty, so the content is never there without the mark.
        if cfg!(target_os = "macos") {
            let mark = Command::new("/usr/bin/xattr").args(["-w", "com.apple.quarantine", "0083;00000000;still;"]).arg(&path).status();
            if !mark.is_ok_and(|status| status.success()) {
                let _ = fs::remove_file(&path);
                bail!("macOS would not mark the file as downloaded");
            }
        }
        file.write_all(bytes)?;
        return Ok(path);
    }
    bail!("there are too many files called {clean}")
}

#[cfg(not(test))]
pub fn copy(text: &str) -> Result<()> {
    let mut child = Command::new("/usr/bin/pbcopy").env("LC_CTYPE", "UTF-8").stdin(std::process::Stdio::piped()).spawn()?;
    child.stdin.take().context("pbcopy")?.write_all(text.as_bytes())?;
    child.wait()?;
    Ok(())
}

#[cfg(not(test))]
pub fn pasted() -> Result<String> {
    let out = Command::new("/usr/bin/pbpaste").env("LC_CTYPE", "UTF-8").output()?;
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

// Tests have a clipboard of their own, so they leave yours alone.
#[cfg(test)]
thread_local!(static CLIPBOARD: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) });

#[cfg(test)]
pub fn copy(text: &str) -> Result<()> {
    CLIPBOARD.set(text.to_string());
    Ok(())
}

#[cfg(test)]
pub fn pasted() -> Result<String> {
    Ok(CLIPBOARD.with_borrow(Clone::clone))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_named_marked_and_never_replaced() {
        let dir = crate::private::scratch("files");
        let first = keep(&dir, "../../.zshrc", b"x").unwrap();
        assert_eq!(first, dir.join("zshrc"));
        assert_eq!(keep(&dir, "../../.zshrc", b"y").unwrap(), dir.join("1 zshrc"));
        assert_eq!(fs::read(&first).unwrap(), b"x");
        assert_eq!(keep(&dir, "\u{202e}/\n", b"z").unwrap(), dir.join("file"));
        assert!(keep(&dir, &"a".repeat(300), b"z").is_ok());
        if cfg!(target_os = "macos") {
            let mark = Command::new("/usr/bin/xattr").args(["-p", "com.apple.quarantine"]).arg(&first).output().unwrap();
            assert!(String::from_utf8_lossy(&mark.stdout).contains("still"));
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn files_to_send_are_checked_and_photos_lose_their_details() {
        let dir = crate::private::scratch("attach");
        let mut jpeg = Vec::new();
        DynamicImage::new_rgb8(3000, 1500).write_with_encoder(JpegEncoder::new(&mut jpeg)).unwrap();
        // An EXIF block straight after the start marker.
        let exif = [&[0xff, 0xe1, 0, 19][..], b"Exif\0\0GPS-SECRET"].concat();
        jpeg.splice(2..2, exif);
        let path = dir.join("my photo.jpg");
        fs::write(&path, &jpeg).unwrap();
        let photo = attach(&path).unwrap();
        assert_eq!((photo.body["w"].as_u64(), photo.body["h"].as_u64()), (Some(2048), Some(1024)));
        let sent = STANDARD.decode(photo.body["data"].as_str().unwrap()).unwrap();
        assert!(!sent.windows(3).any(|part| part == b"GPS"));
        assert!(attach(&dir).is_err() && attach(&dir.join("none")).is_err());
        fs::write(dir.join("a.txt"), "hi").unwrap();
        assert_eq!(attach(&dir.join("a.txt")).unwrap().label, "file a.txt, 1 KB");
        assert_eq!(typed_path(r"/a/my\ photo\(1\).jpg "), PathBuf::from("/a/my photo(1).jpg"));
        assert_eq!(typed_path("'/a/my photo.jpg'"), PathBuf::from("/a/my photo.jpg"));
        fs::remove_dir_all(dir).unwrap();
    }
}
