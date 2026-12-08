//! Pixel window for the same rows the terminal prints.
//!
//! The photo is the 320 by 240 still. A GIF advances one frame per tick.
//! The terminal client stays on the first frame.

use crate::parse::{self, Item, Kind};
use crate::preview::{self, THUMB_H, THUMB_W};
use crate::thumbs::Stills;
use anyhow::{Context, Result};
use image::{Rgb, RgbImage};
use std::fs::File;
use std::io::Write;
use std::path::Path;

pub(crate) const ROW_H: u32 = 16;
pub(crate) const HEADER: u32 = 22;
pub(crate) const COMPOSER: u32 = 18;
const GIF_PX: u32 = 32;
const CARD_W: u32 = 96;
const CARD_H: u32 = 64;

pub struct Band {
    pub event_id: String,
    pub y: u32,
    pub h: u32,
    pub media: bool,
}

pub struct Paint {
    pub image: RgbImage,
    pub photo_id: String,
    pub photo_caption: String,
    pub photo_xy: (u32, u32),
    pub gif_id: String,
    pub gif_tick: u32,
    pub gif_rgb: [u8; 3],
    pub gif_xy: (u32, u32),
    pub bands: Vec<Band>,
}

pub fn paint(items: &[Item], tick: u32) -> Paint {
    paint_gif(items, tick, &[])
}

pub fn paint_gif(items: &[Item], tick: u32, frames: &[RgbImage]) -> Paint {
    paint_media(items, tick, frames, &Stills::new())
}

/// `stills` holds decoded thumbnails by event id. A photo without one keeps its gradient.
pub fn paint_media(items: &[Item], tick: u32, frames: &[RgbImage], stills: &Stills) -> Paint {
    let width = THUMB_W;
    let mut height = HEADER + 4 + COMPOSER;
    let mut seen_photo = false;
    let mut seen_gif = false;
    for item in items {
        height += ROW_H;
        if item.kind == Kind::Photo && !seen_photo {
            height += THUMB_H;
            seen_photo = true;
        } else if item.kind == Kind::Photo {
            height += CARD_H + 4;
        }
        if item.kind == Kind::Gif && !seen_gif {
            height += GIF_PX + 4;
            seen_gif = true;
        }
    }
    let mut image = RgbImage::from_pixel(width, height.max(1), Rgb([12, 10, 8]));
    fill(&mut image, 0, 0, width, HEADER, Rgb([20, 16, 10]));
    fill(&mut image, 0, HEADER.saturating_sub(1), width, 1, Rgb([240, 196, 72]));
    let room = items
        .first()
        .map(|item| parse::room_title(&item.room_id))
        .unwrap_or_else(|| "room".to_string());
    draw_text(&mut image, 8, 7, "still", Rgb([240, 196, 72]));
    draw_text(&mut image, 52, 7, &room, Rgb([232, 226, 210]));

    let mut y = HEADER + 4;
    let mut photo_id = String::new();
    let mut photo_caption = String::new();
    let mut photo_xy = (0, 0);
    let mut gif_id = String::new();
    let mut gif_rgb = [0, 0, 0];
    let mut gif_xy = (0, 0);
    let mut painted_photo = false;
    let mut painted_gif = false;
    let mut bands = Vec::new();
    let mut people: Vec<String> = Vec::new();
    for item in items {
        let name = item.speaker();
        let tone = if let Some(index) = people.iter().position(|known| known == &name) {
            index
        } else {
            people.push(name.clone());
            people.len() - 1
        };
        let line = format!("{name}  {}", item.blurb());
        let align_right = tone % 2 == 1;
        let band_y = y;
        draw_bubble(&mut image, y, &line, align_right, tone);
        y += ROW_H;
        let mut band_h = ROW_H;
        let mut media = false;
        if item.kind == Kind::Photo && !painted_photo {
            let thumb = match stills.get(&item.event_id) {
                Some(photo) => preview::fit(photo, THUMB_W, THUMB_H),
                None => preview::still(THUMB_W, THUMB_H),
            };
            blit(&mut image, 0, y, &thumb);
            photo_id = item.event_id.clone();
            photo_caption = item.caption.clone().unwrap_or_default();
            photo_xy = (0, y);
            y += THUMB_H;
            band_h += THUMB_H;
            media = true;
            painted_photo = true;
        } else if item.kind == Kind::Photo {
            let card = match stills.get(&item.event_id) {
                Some(photo) => preview::fit(photo, CARD_W, CARD_H),
                None => preview::varied(CARD_W, CARD_H, preview::seed_of(&item.event_id)),
            };
            let x = if align_right { width.saturating_sub(CARD_W + 8) } else { 8 };
            blit(&mut image, x, y, &card);
            y += CARD_H + 4;
            band_h += CARD_H + 4;
            media = true;
        }
        if item.kind == Kind::Gif && !painted_gif {
            let x = if align_right { width.saturating_sub(GIF_PX + 8) } else { 8 };
            gif_rgb = if frames.is_empty() {
                let rgb = preview::gif_pixel(tick);
                fill(&mut image, x, y, GIF_PX, GIF_PX, rgb);
                rgb.0
            } else {
                let frame = &frames[(tick as usize) % frames.len()];
                blit(&mut image, x, y, &preview::cover(frame, GIF_PX, GIF_PX));
                frame.get_pixel(0, 0).0
            };
            gif_id = item.event_id.clone();
            gif_xy = (x, y);
            y += GIF_PX + 4;
            band_h += GIF_PX + 4;
            media = true;
            painted_gif = true;
        }
        bands.push(Band {
            event_id: item.event_id.clone(),
            y: band_y,
            h: band_h,
            media,
        });
    }
    let bar = image.height().saturating_sub(COMPOSER);
    fill(&mut image, 0, bar, width, COMPOSER, Rgb([20, 16, 10]));
    fill(&mut image, 0, bar, width, 1, Rgb([92, 74, 32]));
    draw_text(&mut image, 8, bar + 5, "message", Rgb([140, 124, 86]));
    Paint {
        image,
        photo_id,
        photo_caption,
        photo_xy,
        gif_id,
        gif_tick: tick,
        gif_rgb,
        gif_xy,
        bands,
    }
}

pub fn band_at(bands: &[Band], y: u32) -> Option<usize> {
    bands.iter().position(|band| y >= band.y && y < band.y.saturating_add(band.h))
}

pub const PANEL_H: u32 = 420;

pub struct PanelView {
    pub image: RgbImage,
    pub body_from: u32,
}

/// Oldest and newest body origins for a panel that pins the header and the composer.
/// A short room has no scroll range.
pub fn body_limits(full: &RgbImage) -> Option<(u32, u32)> {
    if full.height() <= PANEL_H {
        return None;
    }
    let header = HEADER.min(full.height());
    let composer = COMPOSER.min(full.height().saturating_sub(header));
    let body_h = PANEL_H - header - composer;
    let max = full.height() - composer - body_h;
    if max <= header { None } else { Some((header, max)) }
}

/// A menu-bar panel: the header, a slice of the thread, and the composer.
pub fn panel_at(full: &RgbImage, origin: u32) -> PanelView {
    let width = full.width().min(THUMB_W).max(1);
    let header = HEADER.min(full.height());
    let composer = COMPOSER.min(full.height().saturating_sub(header));
    if full.height() <= PANEL_H {
        let mut image = RgbImage::new(width, full.height().max(1));
        copy_rows(full, &mut image, 0, 0, full.height());
        return PanelView { image, body_from: header };
    }
    let (min, max) = body_limits(full).unwrap_or((header, header));
    let body_from = origin.clamp(min, max);
    let mut image = RgbImage::new(width, PANEL_H);
    copy_rows(full, &mut image, 0, 0, header);
    let body_h = PANEL_H - header - composer;
    let composer_src = full.height() - composer;
    copy_rows(full, &mut image, body_from, header, body_h);
    copy_rows(full, &mut image, composer_src, PANEL_H - composer, composer);
    PanelView { image, body_from }
}

/// A menu-bar panel: the header, the newest rows, and the composer. A short room is the whole bitmap.
pub fn panel(full: &RgbImage) -> PanelView {
    let origin = body_limits(full).map(|(_, max)| max).unwrap_or(0);
    panel_at(full, origin)
}

pub(crate) fn mark_row(image: &mut RgbImage, y: u32) {
    fill(image, 0, y, 3, ROW_H.min(image.height().saturating_sub(y)), Rgb([240, 196, 72]));
}

pub fn panel_proof(view: &PanelView) -> String {
    format!(
        "panel width={} height={} header={} composer={} body-from={}\n",
        view.image.width(),
        view.image.height(),
        HEADER,
        COMPOSER,
        view.body_from,
    )
}

fn copy_rows(src: &RgbImage, dst: &mut RgbImage, src_y: u32, dst_y: u32, rows: u32) {
    let width = src.width().min(dst.width());
    for row in 0..rows {
        for col in 0..width {
            let sy = src_y + row;
            let dy = dst_y + row;
            if sy < src.height() && dy < dst.height() {
                dst.put_pixel(col, dy, *src.get_pixel(col, sy));
            }
        }
    }
}

pub fn proof(paint: &Paint) -> String {
    let (px, py) = paint.photo_xy;
    let (gx, gy) = paint.gif_xy;
    format!(
        "photo-row {id} caption={caption} thumb={w}x{h} origin={px},{py}\ngif-frame {gid} tick={tick} rgb={r},{g},{b} origin={gx},{gy}\n",
        id = paint.photo_id,
        caption = paint.photo_caption,
        w = THUMB_W,
        h = THUMB_H,
        gid = paint.gif_id,
        tick = paint.gif_tick,
        r = paint.gif_rgb[0],
        g = paint.gif_rgb[1],
        b = paint.gif_rgb[2],
    )
}

pub fn write_ppm(path: &Path, image: &RgbImage) -> Result<()> {
    let mut file = File::create(path).with_context(|| format!("create {}", path.display()))?;
    write!(file, "P6\n{} {}\n255\n", image.width(), image.height())?;
    file.write_all(image.as_raw())?;
    Ok(())
}

/// Physical pixels per source pixel. Two logical pixels keep the 5 by 7 glyphs
/// readable. The scale shrinks when that size would not fit the monitor, and
/// it stays at least one logical pixel so a Retina display does not show the
/// bitmap at one device pixel per source pixel.
pub(crate) fn present_scale(src_w: u32, src_h: u32, scale_factor: f64, monitor_w: u32, monitor_h: u32) -> u32 {
    let src_w = src_w.max(1);
    let src_h = src_h.max(1);
    let factor = if scale_factor.is_finite() { scale_factor.max(1.0) } else { 1.0 };
    let one_logical = factor.round().max(1.0) as u32;
    let want = (factor * 2.0).round().max(1.0) as u32;
    let max_w = ((monitor_w.max(1) as f64) * 0.92).floor().max(1.0) as u32;
    let max_h = ((monitor_h.max(1) as f64) * 0.88).floor().max(1.0) as u32;
    let fit = (max_w / src_w).min(max_h / src_h).max(1);
    want.min(fit).max(one_logical)
}

pub(crate) fn scale_pack(image: &RgbImage, scale: u32) -> (u32, u32, Vec<u32>) {
    let scale = scale.max(1);
    let width = image.width().saturating_mul(scale).max(1);
    let height = image.height().saturating_mul(scale).max(1);
    let mut pixels = vec![0u32; (width * height) as usize];
    for (x, y, Rgb([r, g, b])) in image.enumerate_pixels() {
        let color = ((*r as u32) << 16) | ((*g as u32) << 8) | (*b as u32);
        for dy in 0..scale {
            let row = (y * scale + dy) * width;
            for dx in 0..scale {
                pixels[(row + x * scale + dx) as usize] = color;
            }
        }
    }
    (width, height, pixels)
}

fn draw_bubble(image: &mut RgbImage, y: u32, text: &str, align_right: bool, tone: usize) {
    let text_px = text.chars().count() as u32 * 6;
    let bubble_w = text_px.saturating_add(8).min(image.width().saturating_sub(8));
    let x = if align_right {
        image.width().saturating_sub(bubble_w + 6)
    } else {
        6
    };
    let fill_color = if tone % 2 == 0 { Rgb([36, 30, 18]) } else { Rgb([18, 32, 38]) };
    let name_color = if tone % 2 == 0 { Rgb([240, 196, 72]) } else { Rgb([120, 196, 214]) };
    fill(image, x, y, bubble_w, 12, fill_color);
    let name_end = text.find("  ").unwrap_or(0);
    let (name, rest) = text.split_at(name_end);
    draw_text(image, x + 4, y + 2, name, name_color);
    let body_x = x + 4 + name.chars().count() as u32 * 6;
    draw_text(image, body_x, y + 2, rest, Rgb([232, 226, 210]));
}

fn fill(image: &mut RgbImage, x: u32, y: u32, w: u32, h: u32, color: Rgb<u8>) {
    for row in y..y.saturating_add(h).min(image.height()) {
        for col in x..x.saturating_add(w).min(image.width()) {
            image.put_pixel(col, row, color);
        }
    }
}

fn blit(image: &mut RgbImage, x: u32, y: u32, src: &RgbImage) {
    for (col, row, pixel) in src.enumerate_pixels() {
        let dx = x + col;
        let dy = y + row;
        if dx < image.width() && dy < image.height() {
            image.put_pixel(dx, dy, *pixel);
        }
    }
}

fn draw_text(image: &mut RgbImage, x: u32, y: u32, text: &str, color: Rgb<u8>) {
    let mut cursor = x;
    for ch in text.chars() {
        let bits = glyph(ch);
        for (row, row_bits) in bits.iter().enumerate() {
            for col in 0..5 {
                if row_bits & (1 << (4 - col)) == 0 {
                    continue;
                }
                let px = cursor + col;
                let py = y + row as u32;
                if px < image.width() && py < image.height() {
                    image.put_pixel(px, py, color);
                }
            }
        }
        cursor += 6;
        if cursor >= image.width() {
            break;
        }
    }
}

fn glyph(ch: char) -> [u8; 7] {
    if let Some(bits) = lower_glyph(ch) {
        return bits;
    }
    match ch.to_ascii_uppercase() {
        ' ' => [0, 0, 0, 0, 0, 0, 0],
        'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        'D' => [0x1E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1E],
        'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        'G' => [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0E],
        'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'J' => [0x01, 0x01, 0x01, 0x01, 0x11, 0x11, 0x0E],
        'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        'M' => [0x11, 0x1B, 0x15, 0x11, 0x11, 0x11, 0x11],
        'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'W' => [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11],
        'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F],
        '3' => [0x0E, 0x11, 0x01, 0x06, 0x01, 0x11, 0x0E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        ',' => [0, 0, 0, 0, 0x04, 0x04, 0x08],
        '.' => [0, 0, 0, 0, 0, 0x0C, 0x0C],
        '-' => [0, 0, 0, 0x1F, 0, 0, 0],
        '?' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x00, 0x04],
        ':' => [0x00, 0x0C, 0x0C, 0x00, 0x0C, 0x0C, 0x00],
        '/' => [0x01, 0x01, 0x02, 0x04, 0x08, 0x10, 0x10],
        '+' => [0x04, 0x04, 0x1F, 0x04, 0x04, 0x00, 0x00],
        '!' => [0x04, 0x04, 0x04, 0x04, 0x04, 0x00, 0x04],
        '\'' => [0x0C, 0x0C, 0x08, 0, 0, 0, 0],
        _ => [0x1F, 0, 0, 0, 0, 0, 0x1F],
    }
}

fn lower_glyph(ch: char) -> Option<[u8; 7]> {
    Some(match ch {
        'a' => [0x00, 0x00, 0x0E, 0x01, 0x0F, 0x11, 0x0F],
        'b' => [0x10, 0x10, 0x1E, 0x11, 0x11, 0x11, 0x1E],
        'c' => [0x00, 0x00, 0x0E, 0x10, 0x10, 0x10, 0x0E],
        'd' => [0x01, 0x01, 0x0F, 0x11, 0x11, 0x11, 0x0F],
        'e' => [0x00, 0x00, 0x0E, 0x11, 0x1F, 0x10, 0x0E],
        'f' => [0x06, 0x08, 0x1C, 0x08, 0x08, 0x08, 0x08],
        'g' => [0x00, 0x0F, 0x11, 0x0F, 0x01, 0x11, 0x0E],
        'h' => [0x10, 0x10, 0x16, 0x19, 0x11, 0x11, 0x11],
        'i' => [0x04, 0x00, 0x0C, 0x04, 0x04, 0x04, 0x0E],
        'j' => [0x02, 0x00, 0x06, 0x02, 0x02, 0x12, 0x0C],
        'k' => [0x10, 0x10, 0x12, 0x14, 0x18, 0x14, 0x12],
        'l' => [0x0C, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        'm' => [0x00, 0x00, 0x1A, 0x15, 0x15, 0x15, 0x15],
        'n' => [0x00, 0x00, 0x16, 0x19, 0x11, 0x11, 0x11],
        'o' => [0x00, 0x00, 0x0E, 0x11, 0x11, 0x11, 0x0E],
        'p' => [0x00, 0x00, 0x1E, 0x11, 0x1E, 0x10, 0x10],
        'q' => [0x00, 0x00, 0x0F, 0x11, 0x0F, 0x01, 0x01],
        'r' => [0x00, 0x00, 0x16, 0x19, 0x10, 0x10, 0x10],
        's' => [0x00, 0x00, 0x0F, 0x10, 0x0E, 0x01, 0x1E],
        't' => [0x08, 0x08, 0x1C, 0x08, 0x08, 0x09, 0x06],
        'u' => [0x00, 0x00, 0x11, 0x11, 0x11, 0x13, 0x0D],
        'v' => [0x00, 0x00, 0x11, 0x11, 0x11, 0x0A, 0x04],
        'w' => [0x00, 0x00, 0x11, 0x11, 0x15, 0x15, 0x0A],
        'x' => [0x00, 0x00, 0x11, 0x0A, 0x04, 0x0A, 0x11],
        'y' => [0x00, 0x00, 0x11, 0x11, 0x0F, 0x01, 0x0E],
        'z' => [0x00, 0x00, 0x1F, 0x02, 0x04, 0x08, 0x1F],
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::fold;
    use serde_json::json;

    #[test]
    fn the_photo_is_320_by_240_and_the_gif_frame_changes() {
        let items = fold(&[
            json!({
                "type": "m.room.message",
                "event_id": "$photo",
                "room_id": "!room:local",
                "sender": "@a:local",
                "origin_server_ts": 1,
                "content": {
                    "msgtype": "m.image",
                    "body": "sunset on the roof",
                    "filename": "IMG_1.jpg",
                    "url": "mxc://local/photo"
                }
            }),
            json!({
                "type": "m.room.message",
                "event_id": "$gif",
                "room_id": "!room:local",
                "sender": "@a:local",
                "origin_server_ts": 2,
                "content": {
                    "msgtype": "m.image",
                    "body": "party.gif",
                    "url": "mxc://local/gif",
                    "info": {"mimetype": "image/gif", "is_animated": true}
                }
            }),
        ]);
        let first = paint(&items, 0);
        let second = paint(&items, 1);
        let (x, y) = first.photo_xy;
        assert_eq!(first.image.width(), 320);
        assert_eq!(first.photo_caption, "sunset on the roof");
        let top = first.image.get_pixel(x + 8, y)[0];
        let bottom = first.image.get_pixel(x + 8, y + 239)[0];
        assert!(bottom < top, "still gradient did not darken, top {top} bottom {bottom}");
        assert_ne!(first.gif_rgb, second.gif_rgb);
        assert_eq!(first.image.get_pixel(first.gif_xy.0, first.gif_xy.1).0, first.gif_rgb);
        assert_eq!(second.image.get_pixel(second.gif_xy.0, second.gif_xy.1).0, second.gif_rgb);
    }

    #[test]
    fn the_panel_keeps_the_header_and_the_newest_rows() {
        let mut full = RgbImage::new(320, 700);
        for (x, y, pixel) in full.enumerate_pixels_mut() {
            *pixel = Rgb([(y & 255) as u8, (x & 255) as u8, 1]);
        }
        let view = panel(&full);
        assert_eq!(view.image.width(), 320);
        assert_eq!(view.image.height(), PANEL_H);
        assert!(view.body_from > HEADER, "the panel did not scroll toward the newest rows");
        assert_eq!(view.image.get_pixel(8, 0).0, full.get_pixel(8, 0).0, "header");
        assert_eq!(
            view.image.get_pixel(8, PANEL_H - 1).0,
            full.get_pixel(8, 699).0,
            "composer"
        );
        assert_eq!(view.image.get_pixel(8, HEADER).0, full.get_pixel(8, view.body_from).0);
        assert_ne!(
            view.image.get_pixel(8, HEADER).0,
            full.get_pixel(8, HEADER).0,
            "the panel is showing the top of the thread"
        );
    }

    #[test]
    fn a_short_room_is_the_whole_bitmap() {
        let full = RgbImage::from_pixel(320, 100, Rgb([9, 8, 7]));
        let view = panel(&full);
        assert_eq!(view.image.height(), 100);
        assert_eq!(view.image.get_pixel(0, 50).0, [9, 8, 7]);
    }

    #[test]
    fn a_decoded_gif_paints_its_own_frames() {
        let frames = preview::decode_gif(&preview::sample_gif().unwrap()).unwrap();
        let items = fold(&[json!({
            "type": "m.room.message",
            "event_id": "$gif",
            "room_id": "!room:local",
            "sender": "@a:local",
            "origin_server_ts": 1,
            "content": {
                "msgtype": "m.image",
                "body": "party.gif",
                "url": "mxc://local/gif",
                "info": {"mimetype": "image/gif", "is_animated": true}
            }
        })]);
        let first = paint_gif(&items, 0, &frames);
        let second = paint_gif(&items, 1, &frames);
        assert_eq!(first.gif_rgb, [200, 10, 10]);
        assert_eq!(second.gif_rgb, [10, 10, 200]);
        assert_ne!(first.gif_rgb, second.gif_rgb);
        assert_eq!(first.image.get_pixel(first.gif_xy.0, first.gif_xy.1).0, first.gif_rgb);
        assert_eq!(second.image.get_pixel(second.gif_xy.0, second.gif_xy.1).0, second.gif_rgb);
    }

    #[test]
    fn a_retina_panel_is_drawn_at_two_logical_pixels() {
        let scale = present_scale(320, 420, 2.0, 3024, 1964);
        assert_eq!(scale, 4);
        let mut image = RgbImage::new(1, 1);
        image.put_pixel(0, 0, Rgb([10, 20, 30]));
        let (width, height, pixels) = scale_pack(&image, 2);
        assert_eq!((width, height), (2, 2));
        assert!(pixels.iter().all(|pixel| *pixel == (10 << 16) | (20 << 8) | 30));
        assert_eq!(present_scale(320, 900, 2.0, 2000, 1200), 2);
    }

    #[test]
    fn scrolling_the_panel_reaches_the_older_rows() {
        let mut full = RgbImage::new(320, 700);
        for (x, y, pixel) in full.enumerate_pixels_mut() {
            *pixel = Rgb([(y & 255) as u8, (x & 255) as u8, 1]);
        }
        let newest = panel(&full);
        let older = panel_at(&full, HEADER);
        assert_eq!(older.body_from, HEADER);
        assert_ne!(newest.image.get_pixel(8, HEADER).0, older.image.get_pixel(8, HEADER).0);
        assert_eq!(older.image.get_pixel(8, HEADER).0, full.get_pixel(8, HEADER).0);
        assert_eq!(older.image.get_pixel(8, 0).0, full.get_pixel(8, 0).0);
    }
}
