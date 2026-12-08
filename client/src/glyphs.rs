//! Character cells become pixels: the 8 by 16 Unifont bitmap font, color emoji, and real photos.

use crate::app::{average, App, VISUAL};
use crate::theme;
use anyhow::Result;
use image::{Rgb, RgbImage};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier};
use std::cell::RefCell;
use std::collections::HashMap;
use unicode_width::UnicodeWidthStr;

pub const CELL_W: u32 = 8;
pub const CELL_H: u32 = 16;
/// A 16 by 16 emoji, as color and coverage.
type Emoji = [[u8; 4]; 256];

const EYE: [&str; 16] = [
    "................",
    "................",
    "................",
    ".....######.....",
    "...##......##...",
    "..#...####...#..",
    ".#...######...#.",
    "#....##..##....#",
    "#....##..##....#",
    ".#...######...#.",
    "..#...####...#..",
    "...##......##...",
    ".....######.....",
    "................",
    "................",
    "................",
];

/// Draws the app `cols` by `rows` cells big. The cost depends on the window, not on the chat.
pub fn snapshot(app: &mut App, cols: u16, rows: u16) -> Result<RgbImage> {
    let mut image = cells(app, cols, rows)?;
    photos(app, 1, &mut |x, y, pixel| image.put_pixel(x, y, Rgb(pixel)));
    Ok(image)
}

/// The same without the photos, for a window that paints those at its own resolution.
pub fn cells(app: &mut App, cols: u16, rows: u16) -> Result<RgbImage> {
    let mut cells = Buffer::empty(Rect::new(0, 0, cols, rows));
    VISUAL.set(true);
    let drawn = app.draw(&mut cells);
    VISUAL.set(false);
    drawn?;
    let mut image = RgbImage::new(u32::from(cols) * CELL_W, u32::from(rows) * CELL_H);
    for y in 0..rows {
        let mut x = 0;
        while x < cols {
            let cell = &cells[(x, y)];
            let wide = (cell.symbol().width() as u16).clamp(1, 2).min(cols - x);
            let bold = cell.modifier.contains(Modifier::BOLD);
            paint(&mut image, u32::from(x) * CELL_W, u32::from(y) * CELL_H, cell.symbol(), wide, rgb(cell.fg), rgb(cell.bg), bold);
            x += wide;
        }
    }
    Ok(image)
}

/// Paints the photos on screen, with `scale` pixels for each font pixel.
pub fn photos(app: &App, scale: u32, put: &mut dyn FnMut(u32, u32, [u8; 3])) {
    // A photo opened at full size keeps its own colors.
    let shades = if app.is_viewing() { &[] } else { app.shades() };
    let (cell_w, cell_h) = (CELL_W * scale, CELL_H * scale);
    for placed in &app.placed {
        let Some(photo) = app.picture(&placed.event_id) else { continue };
        let (w, h) = (u32::from(placed.cols) * cell_w, u32::from(placed.rows) * cell_h);
        let clip = u32::from(placed.clip.top()) * cell_h..u32::from(placed.clip.bottom()) * cell_h;
        for y in 0..h {
            let Some(to) = y.checked_add_signed(placed.top * cell_h as i32).filter(|to| clip.contains(to)) else { continue };
            for x in 0..w {
                if placed.play
                    && let Some(pixel) = play_mark(app, x, y, w, h)
                {
                    put(u32::from(placed.x) * cell_w + x, to, pixel);
                    continue;
                }
                let mut pixel = average(photo, x, y, w, h);
                if !shades.is_empty() {
                    pixel = theme::dither(shades, pixel, x / 2, y / 2);
                }
                put(u32::from(placed.x) * cell_w + x, to, pixel);
            }
        }
    }
}

/// The round button in the middle of a video that waits for a click.
fn play_mark(app: &App, x: u32, y: u32, w: u32, h: u32) -> Option<[u8; 3]> {
    let size = (w.min(h) / 6).max(8) as i32;
    let (x, y) = (x as i32 - w as i32 / 2, y as i32 - h as i32 / 2);
    if x * x + y * y > size * size {
        return None;
    }
    let inside = x > -size / 3 && y.abs() * 2 < size - (x + size / 3);
    Some(rgb(if inside { app.theme().on_accent } else { app.theme().accent }).0)
}

fn rgb(color: Color) -> Rgb<u8> {
    match color {
        Color::Rgb(r, g, b) => Rgb([r, g, b]),
        _ => Rgb([16, 14, 10]),
    }
}

#[allow(clippy::too_many_arguments)]
fn paint(image: &mut RgbImage, left: u32, top: u32, symbol: &str, wide: u16, fg: Rgb<u8>, bg: Rgb<u8>, bold: bool) {
    let width = u32::from(wide) * CELL_W;
    for y in 0..CELL_H {
        for x in 0..width {
            image.put_pixel(left + x, top + y, bg);
        }
    }
    if symbol == " " {
        return;
    }
    if let Some(half @ 0..=3) = symbol.chars().next().and_then(|c| u32::from(c).checked_sub(0xe000)) {
        for (y, line) in EYE.iter().enumerate() {
            for x in 0..CELL_W {
                let (across, down) = (x + half % 2 * CELL_W, y as u32);
                let mut on = line.as_bytes()[across as usize] == b'#';
                if half >= 2 {
                    // Struck through, with a gap on each side so the line reads.
                    let off = across as i32 - down as i32;
                    on = (on && off.abs() > 2) || (off.abs() <= 1 && (2..14).contains(&down) && off != -1);
                }
                if on {
                    image.put_pixel(left + x, top + down, fg);
                }
            }
        }
        return;
    }
    if let Some((art, half)) = symbol.chars().next().and_then(crate::icons::half_of) {
        for (y, line) in art.iter().enumerate() {
            for (x, _) in line.bytes().skip((half * CELL_W) as usize).take(CELL_W as usize).enumerate().filter(|(_, spot)| *spot == b'#') {
                image.put_pixel(left + x as u32, top + y as u32, fg);
            }
        }
        return;
    }
    if symbol.chars().any(|c| c >= '\u{1f000}' || c == '\u{fe0f}')
        && let Some(emoji) = emoji(symbol)
    {
        for (index, [r, g, b, cover]) in emoji.iter().enumerate() {
            let (x, y) = (index as u32 % 16, index as u32 / 16);
            if x < width {
                // The color already carries its coverage.
                let mix = |over: u8, under: u8| (u32::from(over) + u32::from(under) * (255 - u32::from(*cover)) / 255).min(255) as u8;
                image.put_pixel(left + x, top + y, Rgb([mix(*r, bg[0]), mix(*g, bg[1]), mix(*b, bg[2])]));
            }
        }
        return;
    }
    // Accents that did not merge into one character are drawn on top of the letter.
    for c in symbol.chars().filter(|c| !matches!(c, '\u{200d}' | '\u{fe00}'..='\u{fe0f}')) {
        let glyph = unifont::get_glyph(c).or_else(|| unifont::get_glyph('\u{25a1}'));
        let Some(glyph) = glyph else { continue };
        for y in 0..CELL_H {
            for x in 0..width {
                let (gx, gy) = (x as usize, y as usize);
                if glyph.get_pixel(gx, gy) || (bold && gx > 0 && glyph.get_pixel(gx - 1, gy)) {
                    image.put_pixel(left + x, top + y, fg);
                }
            }
        }
    }
}

fn emoji(symbol: &str) -> Option<Emoji> {
    thread_local!(static DRAWN: RefCell<HashMap<String, Option<Emoji>>> = RefCell::default());
    DRAWN.with_borrow_mut(|drawn| *drawn.entry(symbol.to_string()).or_insert_with(|| draw_emoji(symbol)))
}

#[cfg(not(target_os = "macos"))]
fn draw_emoji(_: &str) -> Option<Emoji> {
    None
}

#[cfg(target_os = "macos")]
fn draw_emoji(symbol: &str) -> Option<Emoji> {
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
