//! Photos, gifs, stickers, and videos as frames small enough to sit in a chat.
//! Pictures are decoded here, in Rust. A video goes through ffmpeg in a sandbox.

use crate::{preview, voice};
use anyhow::{bail, Context, Result};
use image::codecs::gif::GifDecoder;
use image::codecs::webp::WebPDecoder;
use image::{AnimationDecoder, DynamicImage, ImageDecoder, ImageFormat, Limits, RgbImage, RgbaImage};
use std::io::{BufRead, BufReader, Cursor, Read, Seek, Write};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const SANDBOX: &str = include_str!("reel.sb");
/// The largest video frame. A smaller video keeps its size.
const FILM: (u32, u32) = (960, 720);
/// The largest still. It fills the box in a chat on a Retina screen.
const BIG: (u32, u32) = (640, 480);
/// A frame of something that loops, because all of those are held at once.
const SMALL: (u32, u32) = (320, 240);
const MOST_FRAMES: usize = 96;
const LOOP_FPS: u32 = 12;
const FILM_FPS: u32 = 20;

/// Something to show in a chat. One frame is a still.
pub struct Reel {
    frames: Vec<RgbImage>,
    step: Duration,
    /// The color its see-through parts were drawn on, if it has any.
    pub ground: Option<[u8; 3]>,
}

impl Reel {
    pub fn still(image: RgbImage) -> Self {
        Self { frames: vec![image], step: Duration::from_secs(1), ground: None }
    }

    pub fn looping(frames: Vec<RgbImage>, step: Duration) -> Result<Self> {
        if frames.is_empty() {
            bail!("it has no frames");
        }
        Ok(Self { frames, step: step.clamp(Duration::from_millis(40), Duration::from_secs(2)), ground: None })
    }

    pub fn moves(&self) -> bool {
        self.frames.len() > 1
    }

    pub fn at(&self, since: Duration) -> &RgbImage {
        &self.frames[(since.as_millis() / self.step.as_millis()) as usize % self.frames.len()]
    }

    pub fn size(&self) -> usize {
        self.frames.iter().map(|frame| frame.as_raw().len()).sum()
    }
}

/// Decodes a stranger's bytes. The format comes from the bytes, not from a name. Only something
/// that was sent as a gif, sticker, or video may be one. Its first seconds loop. See-through parts show `ground`.
pub fn decode(bytes: &[u8], may_be_video: bool, ground: [u8; 3]) -> Result<Reel> {
    match image::guess_format(bytes) {
        Ok(ImageFormat::Gif) => {
            let mut decoder = GifDecoder::new(Cursor::new(bytes))?;
            decoder.set_limits(limits())?;
            animation(decoder, ground)
        }
        Ok(ImageFormat::WebP) => {
            let mut decoder = WebPDecoder::new(Cursor::new(bytes))?;
            decoder.set_limits(limits())?;
            if decoder.has_animation() { animation(decoder, ground) } else { still(bytes, ground) }
        }
        Ok(_) => still(bytes, ground),
        // An AVI waits for a click, so fewer kinds of file are read unasked.
        Err(_) if may_be_video && !is_avi(bytes) => {
            let (size, rate) = (scale(SMALL, LOOP_FPS), MOST_FRAMES.to_string());
            let mut child = ffmpeg(bytes, &[], &["-vf", &size, "-frames:v", &rate, "-timelimit", "20"])?;
            let mut output = BufReader::new(child.0.stdout.take().context("ffmpeg output")?);
            let mut frames = Vec::new();
            while frames.len() < MOST_FRAMES
                && let Some(frame) = read_frame(&mut output, SMALL)?
            {
                frames.push(frame);
            }
            Reel::looping(frames, Duration::from_secs(1) / LOOP_FPS)
        }
        Err(err) => Err(err.into()),
    }
}

fn limits() -> Limits {
    let mut limits = Limits::default();
    (limits.max_image_width, limits.max_image_height) = (Some(2048), Some(2048));
    limits
}

fn still(bytes: &[u8], ground: [u8; 3]) -> Result<Reel> {
    let (image, clear) = shrink(preview::upright(bytes)?, BIG, ground);
    Ok(Reel { ground: clear.then_some(ground), ..Reel::still(image) })
}

fn animation<'a>(decoder: impl AnimationDecoder<'a>, ground: [u8; 3]) -> Result<Reel> {
    let (mut frames, mut total, mut clear) = (Vec::new(), Duration::ZERO, false);
    for frame in decoder.into_frames().take(MOST_FRAMES) {
        // A file cut short still shows what it has.
        let Ok(frame) = frame else { break };
        // Browsers read a delay this short as "not set".
        let delay = Duration::from(frame.delay());
        total += if delay < Duration::from_millis(20) { Duration::from_millis(100) } else { delay };
        let (image, see_through) = shrink(frame.into_buffer().into(), SMALL, ground);
        clear |= see_through;
        frames.push(image);
    }
    let count = frames.len().max(1) as u32;
    Ok(Reel { ground: clear.then_some(ground), ..Reel::looping(frames, total / count)? })
}

/// The small picture, and whether any of it was see-through.
fn shrink(image: DynamicImage, (w, h): (u32, u32), ground: [u8; 3]) -> (RgbImage, bool) {
    let image = if image.width() > w || image.height() > h { image.thumbnail(w, h) } else { image };
    if !image.color().has_alpha() {
        return (image.into_rgb8(), false);
    }
    let image: RgbaImage = image.into_rgba8();
    let clear = image.pixels().any(|pixel| pixel.0[3] < 255);
    let flat = RgbImage::from_fn(image.width(), image.height(), |x, y| {
        let [r, g, b, cover] = image.get_pixel(x, y).0;
        let mix = |over: u8, under: u8| ((u32::from(over) * u32::from(cover) + u32::from(under) * (255 - u32::from(cover))) / 255) as u8;
        image::Rgb([mix(r, ground[0]), mix(g, ground[1]), mix(b, ground[2])])
    });
    (flat, clear)
}

/// A video that is playing. Only its newest frame is kept.
pub struct Film {
    _child: Stop,
    next: Arc<Mutex<(Option<RgbImage>, bool)>>,
    pub frame: Option<RgbImage>,
}

impl Film {
    pub const STEP: Duration = Duration::from_millis(1000 / FILM_FPS as u64);

    pub fn start(bytes: &[u8]) -> Result<Self> {
        // `-re` reads at the speed it should be seen.
        let mut child = ffmpeg(bytes, &["-re"], &["-vf", &film_scale(), "-timelimit", "900"])?;
        let mut output = BufReader::new(child.0.stdout.take().context("ffmpeg output")?);
        let next = Arc::new(Mutex::new((None, false)));
        let shared = Arc::clone(&next);
        std::thread::spawn(move || {
            while let Ok(Some(frame)) = read_frame(&mut output, FILM) {
                shared.lock().unwrap().0 = Some(frame);
            }
            shared.lock().unwrap().1 = true;
        });
        Ok(Self { _child: child, next, frame: None })
    }

    /// Takes the newest frame. Returns whether there was one, and whether the video is over.
    pub fn step(&mut self) -> (bool, bool) {
        let mut next = self.next.lock().unwrap();
        let fresh = next.0.take();
        let news = fresh.is_some();
        if news {
            self.frame = fresh;
        }
        (news, next.1)
    }
}

struct Stop(Child);

impl Drop for Stop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn film_scale() -> String {
    let (w, h) = FILM;
    format!("fps={FILM_FPS},scale='min({w},iw)':'min({h},ih)':force_original_aspect_ratio=decrease")
}

fn scale((w, h): (u32, u32), fps: u32) -> String {
    format!("fps={fps},scale={w}:{h}:force_original_aspect_ratio=decrease")
}

fn is_avi(bytes: &[u8]) -> bool {
    bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"AVI ")
}

/// ffmpeg, sandboxed, writing PPM pictures. The video is in a file that already has no name, so
/// nothing is left behind, even after a crash.
fn ffmpeg(bytes: &[u8], before: &[&str], after: &[&str]) -> Result<Stop> {
    let format = if bytes.get(4..8) == Some(b"ftyp") {
        "mov"
    } else if bytes.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) {
        "matroska"
    } else if is_avi(bytes) {
        "avi"
    } else {
        bail!("still cannot show this kind of video");
    };
    if !cfg!(target_os = "macos") {
        bail!("videos play on macOS, where still can sandbox ffmpeg");
    }
    let exe = voice::tool("ffmpeg", "still needs ffmpeg to show this")?.canonicalize()?;
    let path = voice::private_file("still-film")?;
    let file = std::fs::OpenOptions::new().read(true).write(true).open(&path);
    std::fs::remove_file(&path)?;
    let mut file = file?;
    file.write_all(bytes)?;
    file.rewind()?;
    let child = Command::new("/usr/bin/sandbox-exec")
        .args(["-D", &format!("EXE={}", exe.display()), "-p", SANDBOX])
        .arg(&exe)
        .args(["-hide_banner", "-loglevel", "quiet", "-protocol_whitelist", "fd"])
        .args(before)
        .args(["-f", format, "-fd", "0", "-i", "fd:", "-an", "-sn", "-dn"])
        .args(after)
        .args(["-f", "image2pipe", "-c:v", "ppm", "-"])
        .env_clear()
        .current_dir("/")
        .stdin(file)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("still cannot play this here")?;
    Ok(Stop(child))
}

/// One binary PPM picture, or none at the end. A size that was not asked for is refused.
fn read_frame(output: &mut BufReader<ChildStdout>, (most_w, most_h): (u32, u32)) -> Result<Option<RgbImage>> {
    let mut words = Vec::new();
    while words.len() < 4 {
        let mut line = String::new();
        if output.by_ref().take(64).read_line(&mut line)? == 0 {
            return Ok(None);
        }
        words.extend(line.split_whitespace().map(str::to_string));
    }
    let (w, h): (u32, u32) = (words[1].parse()?, words[2].parse()?);
    if words[0] != "P6" || words[3] != "255" || w == 0 || h == 0 || w > most_w || h > most_h {
        bail!("ffmpeg sent something else");
    }
    let mut pixels = vec![0; (w * h * 3) as usize];
    output.read_exact(&mut pixels)?;
    Ok(RgbImage::from_raw(w, h, pixels))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    #[test]
    fn pictures_and_gifs_become_small_frames() {
        let gif = decode(&preview::sample_gif().unwrap(), false, [0; 3]).unwrap();
        assert!(gif.moves() && gif.at(Duration::ZERO) != gif.at(Duration::from_millis(100)));
        assert_eq!(gif.at(Duration::ZERO), gif.at(Duration::from_millis(200)), "it loops");
        let file = |image: DynamicImage, format| {
            let mut out = Cursor::new(Vec::new());
            image.write_to(&mut out, format).unwrap();
            out.into_inner()
        };
        let big = decode(&file(RgbImage::new(2000, 1000).into(), ImageFormat::Jpeg), false, [0; 3]).unwrap();
        assert_eq!(big.at(Duration::ZERO).dimensions(), (640, 320));
        let clear = RgbaImage::from_pixel(9, 9, Rgba([255, 0, 0, 0]));
        let sticker = decode(&file(clear.into(), ImageFormat::WebP), true, [1, 2, 3]).unwrap();
        assert_eq!((sticker.at(Duration::ZERO).dimensions(), sticker.at(Duration::ZERO).get_pixel(4, 4).0), ((9, 9), [1, 2, 3]));
        assert!(sticker.ground == Some([1, 2, 3]) && big.ground.is_none(), "only a see-through picture depends on the theme");
        assert!(decode(b"#EXTM3U\nhttps://example.com/", true, [0; 3]).is_err(), "a playlist is not a video");
        let avi = decode(b"RIFF\0\0\0\0AVI ", true, [0; 3]).err().unwrap().to_string();
        assert!(!avi.contains("no frames"), "an AVI sticker reached ffmpeg");
        assert!(decode(b"\0\0\0\x18ftypmp42", false, [0; 3]).is_err(), "a photo is never given to ffmpeg");
    }

    #[test]
    fn a_video_is_read_inside_the_sandbox() {
        let Ok(tool) = voice::tool("ffmpeg", "") else { return };
        let path = voice::private_file("still-test").unwrap();
        let made = Command::new(tool)
            .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc=s=640x360:d=1", "-pix_fmt", "yuv420p", "-f", "mp4"])
            .arg(&path)
            .stdin(Stdio::null())
            .status();
        let bytes = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(made.unwrap().success());
        let reel = decode(&bytes, true, [0; 3]).unwrap();
        assert_eq!((reel.frames.len(), reel.frames[0].dimensions()), (12, (320, 180)));
        let mut film = Film::start(&bytes).unwrap();
        let (mut frames, began) = (0, std::time::Instant::now());
        loop {
            let (news, over) = film.step();
            frames += usize::from(news);
            if over || began.elapsed() > Duration::from_secs(20) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(frames > 5 && film.frame.unwrap().dimensions() == (640, 360), "{frames} frames");
        // What ffmpeg may not do, tried with another program in the same sandbox.
        let secret = voice::private_file("still-secret").unwrap();
        let cat = |path: &std::path::Path| {
            let mut command = Command::new("/usr/bin/sandbox-exec");
            command.args(["-D", "EXE=/bin/cat", "-p", SANDBOX, "/bin/cat"]).arg(path).stdout(Stdio::null()).stderr(Stdio::null());
            command.status().unwrap().success()
        };
        assert!(cat("/System/Library/CoreServices/SystemVersion.plist".as_ref()), "programs run in it");
        assert!(!cat(&secret), "the sandbox opens no file of the person's");
        std::fs::remove_file(secret).unwrap();
    }
}
