//! The mark and the wordmark, as pixels. Every icon and logo is drawn from here. See docs/BRAND.md.

use crate::theme::{Theme, THEMES};
use image::{Rgb, RgbImage, Rgba, RgbaImage};
use ratatui::style::Color;

/// A speech bubble that is also a picture frame, around one pixel of light.
pub const MARK: [&str; 14] = [
    ".############.",
    "##############",
    "##..........##",
    "##..........##",
    "##..........##",
    "##....oo....##",
    "##....oo....##",
    "##..........##",
    "##..........##",
    "##############",
    ".############.",
    "..###.........",
    "..##..........",
    "..#...........",
];

/// `o` is the same light, as the dot of the i.
pub const WORD: [&str; 14] = [
    "....................##..##",
    "....................##..##",
    "................oo..##..##",
    "..........##....oo..##..##",
    "..........##........##..##",
    "..........##........##..##",
    ".######..#####..##..##..##",
    "#######..#####..##..##..##",
    "##........##....##..##..##",
    "######....##....##..##..##",
    ".######...##....##..##..##",
    ".....##...##....##..##..##",
    "#######...####..##..##..##",
    "######.....###..##..##..##",
];

/// Calls `put(x, y, is_light)` for every lit pixel.
pub fn pixels(art: &[&str], mut put: impl FnMut(u32, u32, bool)) {
    for (y, row) in art.iter().enumerate() {
        for (x, spot) in row.bytes().enumerate().filter(|(_, spot)| *spot != b'.') {
            put(x as u32, y as u32, spot == b'o');
        }
    }
}

fn solid(color: Color) -> Rgba<u8> {
    let [r, g, b] = rgb(color);
    Rgba([r, g, b, 255])
}

fn rgb(color: Color) -> [u8; 3] {
    let Color::Rgb(r, g, b) = color else { unreachable!("themes are rgb") };
    [r, g, b]
}

fn stamp(image: &mut RgbImage, art: &[&str], left: u32, top: u32, size: u32, theme: &Theme) {
    pixels(art, |x, y, light| {
        let color = Rgb(rgb(if light { theme.accent } else { theme.text }));
        for (dx, dy) in (0..size).flat_map(|dy| (0..size).map(move |dx| (dx, dy))) {
            image.put_pixel(left + x * size + dx, top + y * size + dy, color);
        }
    });
}

/// Sizes macOS asks for. Each one is drawn, not resampled, so the pixels stay square.
pub const ICONSET: &[(&str, u32)] = &[
    ("icon_16x16.png", 16),
    ("icon_16x16@2x.png", 32),
    ("icon_32x32.png", 32),
    ("icon_32x32@2x.png", 64),
    ("icon_128x128.png", 128),
    ("icon_128x128@2x.png", 256),
    ("icon_256x256.png", 256),
    ("icon_256x256@2x.png", 512),
    ("icon_512x512.png", 512),
    ("icon_512x512@2x.png", 1024),
];

/// The same icon for Windows, with every size it asks for in one file.
pub fn ico() -> image::ImageResult<Vec<u8>> {
    let sizes = [16u32, 32, 48, 64, 256];
    let (mut head, mut pictures) = ([0u16, 1, sizes.len() as u16].map(u16::to_le_bytes).concat(), Vec::new());
    for side in sizes {
        let mut png = std::io::Cursor::new(Vec::new());
        app_icon_at(side).write_to(&mut png, image::ImageFormat::Png)?;
        // 256 does not fit in a byte, and is written as 0.
        head.extend([side as u8, side as u8, 0, 0, 1, 0, 32, 0]);
        head.extend((png.get_ref().len() as u32).to_le_bytes());
        head.extend((6 + 16 * sizes.len() as u32 + pictures.len() as u32).to_le_bytes());
        pictures.extend(png.into_inner());
    }
    Ok([head, pictures].concat())
}

/// The Dock icon. A full square of ink: macOS rounds it, and a frame drawn inside that square is shown again inside the Dock's own.
pub fn app_icon() -> RgbaImage {
    app_icon_at(1024)
}

/// `side` is a multiple of 16. The mark is 14 pixels of that grid, centered, scaled by a whole number.
pub fn app_icon_at(side: u32) -> RgbaImage {
    let theme = &THEMES[0];
    let mut icon = RgbaImage::from_pixel(side, side, solid(theme.ink));
    let cell = side / 16;
    let origin = (side - 14 * cell) / 2;
    pixels(&MARK, |x, y, light| {
        let color = solid(if light { theme.accent } else { theme.text });
        for (dx, dy) in (0..cell).flat_map(|dy| (0..cell).map(move |dx| (dx, dy))) {
            icon.put_pixel(origin + x * cell + dx, origin + y * cell + dy, color);
        }
    });
    icon
}

/// The mark and the name in all six themes.
pub fn sheet() -> RgbImage {
    let (wide, high) = (480, 300);
    let mut sheet = RgbImage::new(wide * 3, high * 2);
    for (n, theme) in THEMES.iter().enumerate() {
        let (left, top) = (n as u32 % 3 * wide, n as u32 / 3 * high);
        for (x, y) in (0..high).flat_map(|y| (0..wide).map(move |x| (x, y))) {
            sheet.put_pixel(left + x, top + y, Rgb(rgb(theme.ink)));
        }
        stamp(&mut sheet, &MARK, left + 60, top + 94, 8, theme);
        stamp(&mut sheet, &WORD, left + 212, top + 70, 8, theme);
    }
    sheet
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brand_art_is_even_and_the_icon_fills_its_square() {
        for art in [&MARK[..], &WORD[..]] {
            assert!(art.iter().all(|row| row.len() == art[0].len()));
            assert_eq!(art.concat().matches('o').count(), 4, "one light");
        }
        let icon = app_icon();
        let corner = *icon.get_pixel(0, 0);
        let field = *icon.get_pixel(512, 512);
        assert_eq!(icon.dimensions(), (1024, 1024));
        assert_eq!(corner, field, "the corners are the same ink as the field, so macOS has one shape to round");
        assert!(icon.pixels().all(|pixel| pixel[3] == 255));
        let light = *icon.get_pixel(64 + 6 * 64 + 32, 64 + 5 * 64 + 32);
        assert_ne!(light, field);
        assert_eq!(app_icon_at(16).get_pixel(0, 0)[3], 255);
    }
}
