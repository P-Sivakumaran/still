//! The address book's pictures. Until a photo comes, each person gets a small pattern of their own.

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

/// Draws the picture in `cols` by `rows` cells. Each cell is two pixels tall.
pub fn draw(buf: &mut Buffer, (x, y): (u16, u16), (cols, rows): (u16, u16), look: &Theme, room_id: &str) {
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
}
