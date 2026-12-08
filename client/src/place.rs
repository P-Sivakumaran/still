//! Where the panel and the window sit, in points from the top left of the main screen.

use std::fmt;

/// Panel sizes in points, at normal text. Wide has room for the list beside the chat.
pub const SIZES: [(&str, i32, i32); 5] = [("small", 320, 320), ("medium", 400, 480), ("large", 560, 640), ("tall", 320, 640), ("wide", 640, 480)];

/// How much the panel grows with its text. Smaller text shows more instead.
pub fn growth(own: i32, zoom: i32) -> f64 {
    (f64::from((own + zoom).clamp(1, 8)) / f64::from(own.max(1))).max(1.0)
}

/// How much of the top line has to be on a screen, so it can be grabbed.
const GRIP: i32 = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {} {} {}", self.x, self.y, self.w, self.h)
    }
}

impl Place {
    pub fn parse(text: &str) -> Option<Self> {
        let numbers: Vec<i32> = text.split(' ').map(str::parse).collect::<Result<_, _>>().ok()?;
        match numbers[..] {
            // A damaged setting is no setting.
            [x, y, w, h] if [x, y].iter().all(|at| at.abs() < 100_000) && [w, h].iter().all(|side| (1..100_000).contains(side)) => {
                Some(Self { x, y, w, h })
            }
            _ => None,
        }
    }

    fn shared(self, other: Self) -> (i32, i32) {
        let along = |a: i32, aw: i32, b: i32, bw: i32| ((a + aw).min(b + bw) - a.max(b)).max(0);
        (along(self.x, self.w, other.x, other.w), along(self.y, self.h, other.y, other.h))
    }

    /// The screen that shows most of this, or the main one.
    pub fn screen(self, screens: &[Self]) -> Option<Self> {
        let area = |screen: &&Self| {
            let (w, h) = self.shared(**screen);
            i64::from(w) * i64::from(h)
        };
        screens.iter().filter(|screen| area(screen) > 0).max_by_key(area).or(screens.first()).copied()
    }

    /// The same place, if its top line can be reached. Otherwise the nearest one that fits,
    /// because a screen can be unplugged.
    pub fn reachable(self, screens: &[Self]) -> Self {
        let Some(screen) = self.screen(screens) else { return self };
        let sized = Self { w: self.w.min(screen.w), h: self.h.min(screen.h), ..self };
        let top = Self { h: 16, ..sized };
        let (across, down) = screens.iter().map(|screen| top.shared(*screen)).max_by_key(|(w, h)| i64::from(*w) * i64::from(*h)).unwrap_or((0, 0));
        if across >= GRIP.min(sized.w) && down == top.h {
            return sized;
        }
        Self {
            x: sized.x.clamp(screen.x, screen.x + screen.w - sized.w),
            y: sized.y.clamp(screen.y, screen.y + screen.h - sized.h),
            ..sized
        }
    }

    /// This with another size, and all of it on `screen`.
    pub fn sized(self, (w, h): (i32, i32), screen: Self) -> Self {
        let (w, h) = (w.min(screen.w), h.min(screen.h));
        Self { x: self.x.clamp(screen.x, screen.x + screen.w - w), y: self.y.clamp(screen.y, screen.y + screen.h - h), w, h }
    }

    /// One of nine spots on `screen`, laid out like a number pad: 7 is the top left, 3 the bottom right.
    pub fn at_spot(self, spot: u32, screen: Self) -> Self {
        let (across, down) = ((spot.clamp(1, 9) as i32 - 1) % 3, 2 - (spot.clamp(1, 9) as i32 - 1) / 3);
        Self {
            x: screen.x + (screen.w - self.w).max(0) * across / 2,
            y: screen.y + (screen.h - self.h).max(0) * down / 2,
            ..self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN: Place = Place { x: 0, y: 30, w: 1280, h: 770 };
    const SIDE: Place = Place { x: -1000, y: 0, w: 1000, h: 800 };

    #[test]
    fn a_place_is_kept_and_stays_reachable() {
        let panel = Place { x: -400, y: 50, w: 320, h: 320 };
        assert_eq!(Place::parse(&panel.to_string()), Some(panel));
        for bad in ["", "1 2 3", "1 2 3 x", "1 2 0 4", "1 2 -3 4", "2000000000 2 3 4"] {
            assert_eq!(Place::parse(bad), None, "{bad}");
        }
        assert_eq!(panel.reachable(&[MAIN, SIDE]), panel);
        assert_eq!(panel.reachable(&[MAIN]), Place { x: 0, ..panel }, "its screen was unplugged");
        let hanging = Place { x: 1200, y: 600, ..panel };
        assert_eq!(hanging.reachable(&[MAIN]), hanging, "part of it may hang off the screen");
        assert_eq!(Place { y: 0, ..hanging }.reachable(&[MAIN]).y, 30, "the menu bar does not cover the top line");
        let huge = Place { x: 10, y: 40, w: 5000, h: 5000 }.reachable(&[MAIN]);
        assert_eq!((huge.w, huge.h), (1280, 770));
        assert_eq!(panel.reachable(&[]), panel);
    }

    #[test]
    fn panel_sizes_fit_the_screen_and_follow_the_text() {
        let panel = Place { x: 1000, y: 500, w: 320, h: 320 };
        assert_eq!(panel.sized((560, 640), MAIN), Place { x: 720, y: 160, w: 560, h: 640 });
        assert_eq!(panel.sized((9000, 9000), MAIN), MAIN);
        assert_eq!((growth(2, 0), growth(2, 1), growth(2, -1), growth(1, 1)), (1.0, 1.5, 1.0, 2.0));
        assert_eq!((SIZES[0].1 as u32, SIZES[0].2 as u32), (u32::from(crate::shelf::PANEL_COLS) * 8, u32::from(crate::shelf::PANEL_ROWS) * 16));
    }

    #[test]
    fn nine_spots_are_a_number_pad() {
        let panel = Place { x: 5, y: 5, w: 320, h: 320 };
        let at = |spot| {
            let place = panel.at_spot(spot, MAIN);
            (place.x, place.y)
        };
        assert_eq!((at(7), at(9), at(5)), ((0, 30), (960, 30), (480, 255)));
        assert_eq!((at(1), at(3)), ((0, 480), (960, 480)));
    }
}
