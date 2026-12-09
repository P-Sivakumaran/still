//! The address book's pictures. A photo is drawn in two colors from the look.
//! Until one comes, each person gets a small pattern of their own.

use ratatui::buffer::Buffer;
use ratatui::style::{Color, Style};

use crate::preview::seed_of;
use crate::theme::Theme;

/// The sender id of the person whose direct chat this is.
pub fn sender_of(room_id: &str) -> String {
    format!("@{}", room_id.trim_start_matches('!'))
}

/// A 5 by 5 pattern, mirrored left to right, from the person's id.
pub fn pattern(room_id: &str) -> [[bool; 5]; 5] {
    // A second mix, so the pattern does not follow the color.
    let mut bits = seed_of(&format!("{room_id}#face")).rotate_left(7);
    let mut rows = [[false; 5]; 5];
    for row in &mut rows {
        for x in 0..3 {
            row[x] = bits & 1 == 1;
            row[4 - x] = row[x];
            bits >>= 1;
        }
    }
    // An empty or full square says nothing about who it is.
    let on = rows.iter().flatten().filter(|&&on| on).count();
    if !(5..=20).contains(&on) {
        rows[1] = [false, true, false, true, false];
        rows[3] = [true, false, true, false, true];
    }
    rows
}

/// The person's color, the same as the bar beside their messages.
pub fn color(look: &Theme, room_id: &str) -> Color {
    look.tones[seed_of(&sender_of(room_id)) as usize % look.tones.len()]
}

/// The light of one pixel of a `wide` by `tall` picture, from 0 to 1, averaged from 16 by 16 levels.
fn light(levels: &[u8], (px, py): (u32, u32), (wide, tall): (u32, u32)) -> f32 {
    let span = |p: u32, of: u32| (p * 16 / of)..((p + 1) * 16 / of).max(p * 16 / of + 1);
    let (mut sum, mut n) = (0u32, 0u32);
    for sy in span(py, tall) {
        for sx in span(px, wide) {
            sum += char::from(levels[(sy * 16 + sx) as usize]).to_digit(16).unwrap_or(0);
            n += 1;
        }
    }
    sum as f32 / (n.max(1) * 15) as f32
}

/// The color between `dark` and `bright`, in five steps, so the picture stays pixel art.
fn shade(dark: Color, bright: Color, light: f32) -> Color {
    let (Color::Rgb(r0, g0, b0), Color::Rgb(r1, g1, b1)) = (dark, bright) else { return if light < 0.5 { dark } else { bright } };
    let step = (light.clamp(0.0, 1.0) * 4.0).round() / 4.0;
    let mix = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * step).round() as u8;
    Color::Rgb(mix(r0, r1), mix(g0, g1), mix(b0, b1))
}

fn brightness(color: Color) -> u32 {
    match color {
        Color::Rgb(r, g, b) => 299 * u32::from(r) + 587 * u32::from(g) + 114 * u32::from(b),
        _ => 0,
    }
}

/// Draws the picture in `cols` by `rows` cells. Each cell is two pixels tall.
/// `levels` is the person's photo, or empty for their pattern.
pub fn draw(buf: &mut Buffer, (x, y): (u16, u16), (cols, rows): (u16, u16), look: &Theme, room_id: &str, levels: &str) {
    if crate::store::is_face(levels) {
        let (tone, lift) = (color(look, room_id), look.lift);
        // Light parts of the photo take the lighter color, so a light look does not show a negative.
        // The other end is the raised color, not the screen, so the picture keeps its edge.
        let (dark, bright) = if brightness(tone) >= brightness(lift) { (lift, tone) } else { (tone, lift) };
        let size = (u32::from(cols.max(1)), u32::from((rows * 2).max(1)));
        let at = |px: u16, py: u16| shade(dark, bright, light(levels.as_bytes(), (u32::from(px), u32::from(py)), size));
        for row in 0..rows {
            for col in 0..cols {
                if let Some(cell) = buf.cell_mut((x + col, y + row)) {
                    cell.set_symbol("▀").set_style(Style::new().fg(at(col, row * 2)).bg(at(col, row * 2 + 1)));
                }
            }
        }
        return;
    }
    let shape = pattern(room_id);
    let (fg, bg) = (color(look, room_id), look.lift);
    // A border of one pattern step keeps the shape off the edge.
    let at = |px: u16, py: u16| {
        let (gx, gy) = (u32::from(px) * 7 / u32::from(cols.max(1)), u32::from(py) * 7 / u32::from((rows * 2).max(1)));
        (1..6).contains(&gx) && (1..6).contains(&gy) && shape[gy as usize - 1][gx as usize - 1]
    };
    for row in 0..rows {
        for col in 0..cols {
            let (top, bottom) = (at(col, row * 2), at(col, row * 2 + 1));
            let pick = |on: bool| if on { fg } else { bg };
            if let Some(cell) = buf.cell_mut((x + col, y + row)) {
                cell.set_symbol("▀").set_style(Style::new().fg(pick(top)).bg(pick(bottom)));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_person_gets_a_lasting_pattern_with_something_in_it() {
        let ann = pattern("!wa/61400000001@s.whatsapp.net");
        assert_eq!(ann, pattern("!wa/61400000001@s.whatsapp.net"), "the same every time");
        assert_ne!(ann, pattern("!wa/61400000002@s.whatsapp.net"), "a neighbor looks different");
        for id in (0..200).map(|n| format!("!wa/{n}@s.whatsapp.net")) {
            let shape = pattern(&id);
            let on = shape.iter().flatten().filter(|&&on| on).count();
            assert!((5..=20).contains(&on), "{id}");
            assert!(shape.iter().all(|row| row[0] == row[4] && row[1] == row[3]), "mirrored");
        }
    }

    #[test]
    fn a_photo_is_drawn_light_to_light_in_every_look() {
        // Dark on the left half, light on the right.
        let levels: String = (0..256).map(|i| if i % 16 < 8 { '0' } else { 'f' }).collect();
        for look in &crate::theme::THEMES {
            let mut buf = Buffer::empty(ratatui::layout::Rect::new(0, 0, 4, 2));
            draw(&mut buf, (0, 0), (4, 2), look, "!wa/1@s.whatsapp.net", &levels);
            let (left, right) = (buf[(0, 0)].fg, buf[(3, 1)].bg);
            assert_ne!(left, right, "{}", look.name);
            assert!(brightness(right) > brightness(left), "{}: light stays light", look.name);
        }
        // Halves of a 16 pixel picture average to its middle.
        assert!((light(levels.as_bytes(), (0, 0), (1, 1)) - 0.5).abs() < 0.01);
    }
}
