//! The looks. Every text color is held to a 4.5 to 1 contrast by a test.

use ratatui::style::Color;

pub struct Theme {
    pub name: &'static str,
    /// The screen.
    pub ink: Color,
    /// The chosen chat, and your own messages.
    pub lift: Color,
    pub text: Color,
    pub dim: Color,
    pub rule: Color,
    pub accent: Color,
    /// Text on the accent.
    pub on_accent: Color,
    pub tones: &'static [Color],
    /// Photos are dithered to these, dark to light. Empty keeps full color.
    pub shades: &'static [[u8; 3]],
}

const fn hex(rgb: u32) -> Color {
    Color::Rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

pub static THEMES: [Theme; 6] = [
    Theme {
        name: "amber",
        ink: hex(0x100e0a),
        lift: hex(0x2a220c),
        text: hex(0xe8e2d2),
        dim: hex(0xa69672),
        rule: hex(0x5c4a20),
        accent: hex(0xf0c448),
        on_accent: hex(0x100e0a),
        tones: &[hex(0x78c4d6), hex(0xc49ad6), hex(0x8cc496), hex(0xe08c78), hex(0x96aae6)],
        shades: &[],
    },
    Theme {
        name: "phosphor",
        ink: hex(0x04100a),
        lift: hex(0x0b2a18),
        text: hex(0x8cf5ac),
        dim: hex(0x4fae6e),
        rule: hex(0x1d5a34),
        accent: hex(0xc8ffd6),
        on_accent: hex(0x04100a),
        tones: &[hex(0x52e080), hex(0xa8e86c), hex(0x5cdcc0)],
        shades: &[[4, 16, 10], [18, 66, 36], [42, 128, 72], [84, 196, 118], [168, 250, 190]],
    },
    Theme {
        name: "pocket",
        ink: hex(0xc4cfa1),
        lift: hex(0xadba86),
        text: hex(0x1b2a16),
        dim: hex(0x3a4c2c),
        rule: hex(0x7f8f5e),
        accent: hex(0x24381c),
        on_accent: hex(0xd4dfb1),
        tones: &[hex(0x24381c), hex(0x3a4c2c)],
        shades: &[[27, 42, 22], [78, 98, 56], [139, 155, 104], [196, 207, 161]],
    },
    Theme {
        name: "paper",
        ink: hex(0xffffff),
        lift: hex(0xe4e4e4),
        text: hex(0x000000),
        dim: hex(0x555555),
        rule: hex(0x999999),
        accent: hex(0x000000),
        on_accent: hex(0xffffff),
        tones: &[hex(0x000000)],
        shades: &[[0, 0, 0], [255, 255, 255]],
    },
    Theme {
        name: "dos",
        ink: hex(0x0000a0),
        lift: hex(0x00006c),
        text: hex(0xf4f4f4),
        dim: hex(0xa8b4e0),
        rule: hex(0x6878d0),
        accent: hex(0xffff55),
        on_accent: hex(0x00006c),
        tones: &[hex(0x55ffff), hex(0x7dff7d), hex(0xffb0ff), hex(0xffb8a0)],
        shades: &[],
    },
    Theme {
        name: "teletext",
        ink: hex(0x000000),
        lift: hex(0x00005f),
        text: hex(0xffffff),
        dim: hex(0x00d8d8),
        rule: hex(0x3c3cff),
        accent: hex(0xffff00),
        on_accent: hex(0x000000),
        tones: &[hex(0x00ff00), hex(0x00ffff), hex(0xff7cff), hex(0xff8080)],
        shades: &[],
    },
];

/// Ordered dithering, so a photo keeps its shape with a handful of colors.
pub fn dither(shades: &[[u8; 3]], pixel: [u8; 3], x: u32, y: u32) -> [u8; 3] {
    const BAYER: [u32; 16] = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5];
    let [r, g, b] = pixel.map(u32::from);
    // A little more contrast, because few colors flatten a photo.
    let light = ((r * 299 + g * 587 + b * 114) / 1000 * 13 / 10).saturating_sub(38).min(255);
    let step = light * (shades.len() as u32 - 1) * 16 + (BAYER[(y % 4 * 4 + x % 4) as usize] * 255 + 127);
    shades[((step / (255 * 16)) as usize).min(shades.len() - 1)]
}

/// The same colors blended smoothly. Terminal cells are too coarse for dithering.
pub fn tint(shades: &[[u8; 3]], pixel: [u8; 3]) -> [u8; 3] {
    let [r, g, b] = pixel.map(u32::from);
    let at = (r * 299 + g * 587 + b * 114) / 1000 * (shades.len() as u32 - 1);
    let (low, part) = ((at / 255) as usize, at % 255);
    let high = (low + 1).min(shades.len() - 1);
    std::array::from_fn(|n| ((u32::from(shades[low][n]) * (255 - part) + u32::from(shades[high][n]) * part) / 255) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn light(color: Color) -> f64 {
        let Color::Rgb(r, g, b) = color else { panic!("{color}") };
        let part = |v: u8| {
            let v = f64::from(v) / 255.0;
            if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * part(r) + 0.7152 * part(g) + 0.0722 * part(b)
    }

    #[test]
    fn theme_text_is_readable() {
        for theme in &THEMES {
            let mut pairs = vec![(theme.on_accent, theme.accent)];
            for &color in [theme.text, theme.dim, theme.accent].iter().chain(theme.tones) {
                pairs.extend([(color, theme.ink), (color, theme.lift)]);
            }
            for (front, back) in pairs {
                let (a, b) = (light(front), light(back));
                let contrast = (a.max(b) + 0.05) / (a.min(b) + 0.05);
                assert!(contrast >= 4.5, "{}: {front} on {back} is {contrast:.2}", theme.name);
            }
        }
    }

    #[test]
    fn theme_dither_keeps_black_and_white() {
        let shades = THEMES[3].shades;
        for at in 0..16 {
            assert_eq!(dither(shades, [0; 3], at % 4, at / 4), [0; 3]);
            assert_eq!(dither(shades, [255; 3], at % 4, at / 4), [255; 3]);
        }
        assert_eq!([tint(shades, [0; 3]), tint(shades, [255; 3])], [[0; 3], [255; 3]]);
        let white = (0..16).filter(|at| dither(shades, [128; 3], at % 4, at / 4) == [255; 3]).count();
        assert!((7..=9).contains(&white), "{white}");
    }
}
