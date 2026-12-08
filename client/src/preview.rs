//! Draw one still with ratatui-image. Half-blocks need no terminal query.

use crate::parse::Kind;
use crate::protocol::image_protocol;
use anyhow::{bail, Context, Result};
use image::codecs::gif::{GifDecoder, GifEncoder, Repeat};
use image::{AnimationDecoder, Delay, DynamicImage, Frame, ImageDecoder, Rgb, RgbImage, Rgba, RgbaImage};
use std::io::Cursor;
use std::time::Duration;
use ratatui::layout::Size;
use ratatui_image::picker::{Picker, ProtocolType};
use ratatui_image::protocol::Protocol;
use ratatui_image::{Image, Resize};

/// Cells for one photo or GIF card under its message. The pixel window keeps the 320 by 240 still.
pub const ROW_COLS: u32 = 26;
pub const ROW_ROWS: u32 = 5;

pub const THUMB_W: u32 = 320;
pub const THUMB_H: u32 = 240;

/// One thumbnail size for every machine. The terminal scales this into cells.
pub fn still(width: u32, height: u32) -> RgbImage {
    let mut image = RgbImage::new(width.max(1), height.max(1));
    let span = image.height().saturating_sub(1).max(1);
    for (x, y, pixel) in image.enumerate_pixels_mut() {
        let t = y as u32 * 255 / span;
        *pixel = Rgb([
            ((220 * (255 - t) + 20 * t) / 255) as u8,
            ((120 * (255 - t) + 30 * t) / 255) as u8,
            ((40 * (255 - t) + 80 * t) / 255) as u8,
        ]);
        if x < 4 {
            *pixel = Rgb([240, 220, 40]);
        }
    }
    image
}

/// shortcut: fixture GIFs have no bytes, so this loops two flat frames until a decoded GIF is stored.
pub fn gif_pixel(tick: u32) -> Rgb<u8> {
    if tick % 2 == 0 {
        Rgb([220, 40, 40])
    } else {
        Rgb([20, 40, 180])
    }
}

/// One row still. A GIF is its first frame. Photos shift with `seed` so they are not one repeated sunset.
pub fn row_still(kind: Kind, seed: u32) -> DynamicImage {
    row_still_frame(kind, seed, None)
}

pub fn row_still_frame(kind: Kind, seed: u32, frame: Option<&RgbImage>) -> DynamicImage {
    row_still_media(kind, seed, frame, None)
}

/// `photo` is a decoded thumbnail. It replaces the gradient for a photo row only.
pub fn row_still_media(kind: Kind, seed: u32, frame: Option<&RgbImage>, photo: Option<&RgbImage>) -> DynamicImage {
    let font = Picker::halfblocks().font_size();
    let width = ROW_COLS * u32::from(font.width);
    let height = ROW_ROWS * u32::from(font.height);
    if kind == Kind::Gif {
        let image = match frame {
            Some(frame) => cover(frame, width.max(1), height.max(1)),
            None => RgbImage::from_pixel(width.max(1), height.max(1), gif_pixel(0)),
        };
        DynamicImage::ImageRgb8(image)
    } else if let Some(photo) = photo {
        DynamicImage::ImageRgb8(fit(photo, width, height))
    } else {
        DynamicImage::ImageRgb8(varied(width, height, seed))
    }
}

/// Nearest-neighbor scale. Pixel (0, 0) stays the source's (0, 0).
pub fn cover(src: &RgbImage, width: u32, height: u32) -> RgbImage {
    let width = width.max(1);
    let height = height.max(1);
    let mut image = RgbImage::new(width, height);
    let src_w = src.width().max(1);
    let src_h = src.height().max(1);
    for (x, y, pixel) in image.enumerate_pixels_mut() {
        let sx = (x * src_w / width).min(src_w - 1);
        let sy = (y * src_h / height).min(src_h - 1);
        *pixel = *src.get_pixel(sx, sy);
    }
    image
}

/// Scale to fit inside width by height, keep the aspect ratio, and center on a dark ground.
/// A 320 by 240 request returns exactly that size, with bars when the thumbnail is narrower.
pub fn fit(src: &RgbImage, width: u32, height: u32) -> RgbImage {
    let width = width.max(1);
    let height = height.max(1);
    let (src_w, src_h) = (src.width().max(1), src.height().max(1));
    let (w, h) = if u64::from(src_w) * u64::from(height) >= u64::from(src_h) * u64::from(width) {
        (width, (u64::from(src_h) * u64::from(width) / u64::from(src_w)).max(1) as u32)
    } else {
        ((u64::from(src_w) * u64::from(height) / u64::from(src_h)).max(1) as u32, height)
    };
    let scaled = cover(src, w.min(width), h.min(height));
    let mut out = RgbImage::from_pixel(width, height, Rgb([12, 10, 8]));
    let (ox, oy) = ((width - scaled.width()) / 2, (height - scaled.height()) / 2);
    for (x, y, pixel) in scaled.enumerate_pixels() {
        out.put_pixel(ox + x, oy + y, *pixel);
    }
    out
}

/// Composite each GIF frame onto a canvas. Transparent pixels leave what was already there.
pub fn decode_gif(bytes: &[u8]) -> Result<Vec<RgbImage>> {
    let decoder = GifDecoder::new(Cursor::new(bytes)).context("gif")?;
    let (width, height) = decoder.dimensions();
    let frames = decoder.into_frames().collect_frames().context("gif frames")?;
    if frames.is_empty() || width == 0 || height == 0 {
        bail!("gif has no frames");
    }
    let mut canvas = RgbaImage::from_pixel(width, height, Rgba([0, 0, 0, 255]));
    let mut decoded = Vec::with_capacity(frames.len());
    for frame in &frames {
        let buffer = frame.buffer();
        for (x, y, pixel) in buffer.enumerate_pixels() {
            let dx = frame.left() + x;
            let dy = frame.top() + y;
            if dx < width && dy < height && pixel.0[3] > 0 {
                canvas.put_pixel(dx, dy, *pixel);
            }
        }
        decoded.push(flatten(&canvas));
    }
    Ok(decoded)
}

/// Decode a downloaded thumbnail (PNG, JPEG, or a GIF's first frame) into one RGB still.
/// The format is sniffed from the bytes, so a wrong file name or mime type cannot mislead it.
pub fn decode_still(bytes: &[u8]) -> Result<RgbImage> {
    let image = image::load_from_memory(bytes).context("photo bytes are not a PNG, JPEG, or GIF")?;
    if image.width() == 0 || image.height() == 0 {
        bail!("photo has no pixels");
    }
    Ok(image.to_rgb8())
}

/// A thumbnail the homeserver chose. Dimensions are capped before decoding, because a
/// small file can claim a huge canvas, and a large result is scaled down to keep.
pub fn decode_thumbnail(bytes: &[u8]) -> Result<RgbImage> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    reader.limits(limits);
    let image = reader.decode().context("thumbnail bytes are not a PNG, JPEG, or GIF")?;
    if image.width() == 0 || image.height() == 0 {
        bail!("thumbnail has no pixels");
    }
    if image.width() > THUMB_W || image.height() > THUMB_H {
        return Ok(image.thumbnail(THUMB_W, THUMB_H).to_rgb8());
    }
    Ok(image.to_rgb8())
}

/// A full-size photo from a stranger: turned upright, and no larger than a screen can show.
pub fn decode_photo(bytes: &[u8]) -> Result<RgbImage> {
    Ok(upright(bytes)?.to_rgb8())
}

pub fn upright(bytes: &[u8]) -> Result<DynamicImage> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    let turn = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(turn);
    if image.width() == 0 || image.height() == 0 {
        bail!("photo has no pixels");
    }
    if image.width() > 3000 || image.height() > 3000 {
        image = image.thumbnail(3000, 3000);
    }
    Ok(image)
}

/// Two opaque frames, red then blue, used as the `--gif` sample fixture.
pub fn sample_gif() -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    {
        let mut encoder = GifEncoder::new(&mut bytes);
        encoder.set_repeat(Repeat::Infinite).context("gif repeat")?;
        encoder.encode_frame(solid_frame(200, 10, 10)).context("gif frame")?;
        encoder.encode_frame(solid_frame(10, 10, 200)).context("gif frame")?;
    }
    Ok(bytes)
}

fn solid_frame(red: u8, green: u8, blue: u8) -> Frame {
    let image = RgbaImage::from_pixel(8, 8, Rgba([red, green, blue, 255]));
    Frame::from_parts(image, 0, 0, Delay::from_saturating_duration(Duration::from_millis(100)))
}

fn flatten(image: &RgbaImage) -> RgbImage {
    let mut rgb = RgbImage::new(image.width(), image.height());
    for (x, y, pixel) in image.enumerate_pixels() {
        rgb.put_pixel(x, y, Rgb([pixel.0[0], pixel.0[1], pixel.0[2]]));
    }
    rgb
}

/// Same gradient as [`still`], pushed toward another hour of the day.
pub fn varied(width: u32, height: u32, seed: u32) -> RgbImage {
    let mut image = still(width, height);
    match seed % 5 {
        0 => {}
        1 => recolor(&mut image, |r, g, b| [g, b, r]),
        2 => recolor(&mut image, |r, g, b| [b, r, g]),
        3 => recolor(&mut image, |r, g, b| [r, g.saturating_add(40), b / 2]),
        _ => recolor(&mut image, |r, g, b| [r / 2, g, b.saturating_add(30)]),
    }
    image
}

fn recolor(image: &mut RgbImage, map: impl Fn(u8, u8, u8) -> [u8; 3]) {
    for pixel in image.pixels_mut() {
        let [r, g, b] = pixel.0;
        *pixel = Rgb(map(r, g, b));
    }
}

pub fn seed_of(id: &str) -> u32 {
    id.bytes().fold(2166136261u32, |acc, byte| acc.wrapping_mul(16777619) ^ u32::from(byte))
}

pub fn picker_for(terminal: &str) -> Picker {
    let mut picker = Picker::halfblocks();
    let protocol = match image_protocol(terminal) {
        "kitty" => ProtocolType::Kitty,
        "iterm2" => ProtocolType::Iterm2,
        "sixel" => ProtocolType::Sixel,
        _ => ProtocolType::Halfblocks,
    };
    picker.set_protocol_type(protocol);
    picker
}

pub fn sample_image() -> DynamicImage {
    let width = 20;
    let height = 40;
    let mut image = RgbImage::new(width, height);
    for (x, y, pixel) in image.enumerate_pixels_mut() {
        *pixel = if y < height / 2 {
            Rgb([220, 40, 40])
        } else {
            Rgb([20, 40, 180])
        };
        if x < 2 {
            *pixel = Rgb([240, 220, 40]);
        }
    }
    DynamicImage::ImageRgb8(image)
}

pub fn encode(picker: &Picker, image: DynamicImage) -> Result<Protocol> {
    let font = picker.font_size();
    let columns = image.width().div_ceil(u32::from(font.width)).max(1);
    let rows = image.height().div_ceil(u32::from(font.height)).max(1);
    let size = Size::new(
        u16::try_from(columns).unwrap_or(u16::MAX),
        u16::try_from(rows).unwrap_or(u16::MAX),
    );
    picker
        .new_protocol(image, size, Resize::Fit(None))
        .context("encode still")
}

pub fn halfblock_protocol(image: DynamicImage) -> Result<Protocol> {
    encode(&Picker::halfblocks(), image)
}

pub fn halfblock_widget(protocol: &Protocol) -> Image<'_> {
    Image::new(protocol)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    #[test]
    fn a_still_paints_half_blocks_into_the_terminal_buffer() {
        let protocol = halfblock_protocol(sample_image()).unwrap();
        let backend = TestBackend::new(20, 8);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|frame| {
                frame.render_widget(halfblock_widget(&protocol), frame.area());
            })
            .unwrap();
        let painted = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .any(|cell| cell.symbol().contains('▀'));
        assert!(painted, "half-block still did not reach the buffer");
    }

    #[test]
    fn each_named_protocol_encodes_its_own_still() {
        let cases = [
            ("alacritty", "▀"),
            ("ghostty", "\u{10EEEE}"),
            ("iterm2", "1337"),
            ("foot", "\u{1b}P"),
        ];
        for (terminal, marker) in cases {
            let picker = picker_for(terminal);
            let protocol = encode(&picker, sample_image()).unwrap();
            let backend = TestBackend::new(20, 8);
            let mut terminal_ui = Terminal::new(backend).unwrap();
            terminal_ui
                .draw(|frame| frame.render_widget(halfblock_widget(&protocol), frame.area()))
                .unwrap();
            let text: String = terminal_ui
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|cell| cell.symbol())
                .collect();
            assert!(text.contains(marker), "{terminal} still did not use its protocol: {text}");
        }
    }

    #[test]
    fn a_png_thumbnail_decodes_and_garbage_does_not() {
        let mut bytes = Vec::new();
        let source = RgbImage::from_pixel(3, 2, Rgb([12, 34, 56]));
        DynamicImage::ImageRgb8(source)
            .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
            .unwrap();
        let still = decode_still(&bytes).unwrap();
        assert_eq!((still.width(), still.height()), (3, 2));
        assert_eq!(still.get_pixel(1, 1).0, [12, 34, 56]);
        assert!(decode_still(b"not an image").is_err());
        assert!(decode_still(&[]).is_err());
    }

    #[test]
    fn a_jpeg_thumbnail_decodes() {
        let mut bytes = Vec::new();
        DynamicImage::ImageRgb8(RgbImage::from_pixel(16, 16, Rgb([200, 30, 30])))
            .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Jpeg)
            .unwrap();
        let still = decode_still(&bytes).unwrap();
        assert_eq!((still.width(), still.height()), (16, 16));
        let [r, g, b] = still.get_pixel(8, 8).0;
        assert!(r > 150 && g < 80 && b < 80, "jpeg pixel {r},{g},{b}");
    }

    #[test]
    fn a_photo_row_uses_the_thumbnail_and_a_gif_row_ignores_it() {
        // 26 by 10 is the row's own shape, so it fills the row. A square keeps its shape between bars.
        let thumb = RgbImage::from_pixel(26, 10, Rgb([1, 2, 3]));
        let square = RgbImage::from_pixel(4, 4, Rgb([1, 2, 3]));
        let barred = row_still_media(Kind::Photo, 7, None, Some(&square)).to_rgb8();
        assert_eq!(barred.get_pixel(0, 0).0, [12, 10, 8]);
        assert_eq!(barred.get_pixel(barred.width() / 2, 0).0, [1, 2, 3]);
        let row = row_still_media(Kind::Photo, 7, None, Some(&thumb)).to_rgb8();
        assert!(row.pixels().all(|p| p.0 == [1, 2, 3]));
        let gradient = row_still_media(Kind::Photo, 7, None, None).to_rgb8();
        assert_ne!(gradient.get_pixel(0, 0).0, [1, 2, 3]);
        let gif = row_still_media(Kind::Gif, 7, None, Some(&thumb)).to_rgb8();
        assert_eq!(gif.get_pixel(0, 0).0, gif_pixel(0).0);
    }

    #[test]
    fn fit_keeps_the_aspect_ratio_inside_the_box() {
        let wide = RgbImage::from_pixel(640, 240, Rgb([9, 9, 9]));
        let out = fit(&wide, THUMB_W, THUMB_H);
        assert_eq!((out.width(), out.height()), (THUMB_W, THUMB_H));
        assert_eq!(out.get_pixel(160, 120).0, [9, 9, 9]);
        assert_eq!(out.get_pixel(160, 0).0, [12, 10, 8], "top bar");
        let tall = RgbImage::from_pixel(100, 400, Rgb([9, 9, 9]));
        let out = fit(&tall, THUMB_W, THUMB_H);
        assert_eq!(out.get_pixel(0, 120).0, [12, 10, 8], "side bar");
        assert_eq!(out.get_pixel(160, 120).0, [9, 9, 9]);
    }

    #[test]
    fn a_two_frame_gif_decodes_both_colors_and_garbage_does_not() {
        let bytes = sample_gif().unwrap();
        let frames = decode_gif(&bytes).unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].get_pixel(0, 0).0, [200, 10, 10]);
        assert_eq!(frames[1].get_pixel(0, 0).0, [10, 10, 200]);
        assert_ne!(frames[0].get_pixel(0, 0).0, frames[1].get_pixel(0, 0).0);
        assert!(decode_gif(b"not a gif").is_err());
    }
}
