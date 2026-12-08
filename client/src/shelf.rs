//! Menu-bar and tray presence. A click opens the panel. A second click inside
//! the double-click interval promotes it to a window. A later click closes it.

use crate::input::{Key, Mods};
use crate::parse::Item;
use crate::thumbs::{Feed, Stills};
use anyhow::{bail, Result};

pub const DOUBLE_CLICK_MS: u64 = 500;
/// The panel, in 8 by 16 cells: 320 by 320 points, the size of a menu.
pub const PANEL_COLS: u16 = 40;
pub const PANEL_ROWS: u16 = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Face {
    Terminal,
    Window,
    Shelf,
}

/// `window` is an explicit pixel window. `shelf` is an explicit menu bar.
/// A bundled app with neither flag sits in the menu bar.
pub fn face(window: bool, shelf: bool, bundled: bool) -> Face {
    if window {
        Face::Window
    } else if shelf || bundled {
        Face::Shelf
    } else {
        Face::Terminal
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuKey {
    Quit,
    Dismiss,
    Pass,
}

/// Esc and Command-W put the panel away. q and Command-Q leave.
pub fn menu_key(key: Key, mods: Mods) -> MenuKey {
    match key {
        Key::Char('q') if mods.logo || !(mods.ctrl || mods.alt || mods.logo) => MenuKey::Quit,
        Key::Char('w') if mods.logo => MenuKey::Dismiss,
        Key::Esc if !(mods.ctrl || mods.logo) => MenuKey::Dismiss,
        _ => MenuKey::Pass,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presence {
    Tucked,
    Panel,
    Window,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShelfEvent {
    Click,
    Outside,
    Escape,
    Close,
    /// Asked for by name: a button, a key, or the menu.
    Expand,
}

impl Presence {
    pub fn as_str(self) -> &'static str {
        match self {
            Presence::Tucked => "tucked",
            Presence::Panel => "panel",
            Presence::Window => "window",
        }
    }
}

pub fn advance(state: Presence, event: ShelfEvent, since_open_ms: u64) -> Presence {
    match (state, event) {
        (Presence::Window, ShelfEvent::Expand) => Presence::Panel,
        (_, ShelfEvent::Expand) => Presence::Window,
        (Presence::Tucked, ShelfEvent::Click) => Presence::Panel,
        (Presence::Panel, ShelfEvent::Click) if since_open_ms <= DOUBLE_CLICK_MS => Presence::Window,
        (Presence::Panel, ShelfEvent::Click | ShelfEvent::Outside | ShelfEvent::Escape) => Presence::Tucked,
        (Presence::Window, ShelfEvent::Close | ShelfEvent::Escape) => Presence::Tucked,
        (state, _) => state,
    }
}

/// How long after a press takes the focus still hears of both.
const PRESS_MS: u64 = 300;

/// Whether still was in front when its icon was pressed. The press itself takes the focus, which
/// puts the panel away, so a loss a moment ago counts as in front.
pub fn in_front(state: Presence, lost_ms: Option<u64>) -> bool {
    lost_ms.map_or(state != Presence::Tucked, |lost| lost < PRESS_MS)
}

/// A click on the icon opens what is away and puts away what was in front.
pub fn tap(state: Presence, in_front: bool, since_open_ms: u64) -> Presence {
    match state {
        // The press put it away. The release must not bring it back.
        Presence::Tucked if in_front => Presence::Tucked,
        // A moved panel behind other windows comes forward.
        Presence::Panel if !in_front && since_open_ms > DOUBLE_CLICK_MS => Presence::Panel,
        // Not the end of the double click that opened it.
        Presence::Window if in_front && since_open_ms > 2 * DOUBLE_CLICK_MS => Presence::Tucked,
        _ => advance(state, ShelfEvent::Click, since_open_ms),
    }
}

pub fn decide(state: &str, event: &str, since_open_ms: u64) -> Result<Presence> {
    Ok(advance(parse_presence(state)?, parse_event(event)?, since_open_ms))
}

pub fn open(items: &[Item], frames: &[image::RgbImage], stills: Stills, feed: Feed) -> Result<()> {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        return crate::shelf_host::run(items.to_vec(), frames.to_vec(), stills, feed);
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (items, frames, stills, feed);
        bail!("the menu bar shelf is built for macOS and Windows");
    }
}

fn parse_presence(text: &str) -> Result<Presence> {
    match text {
        "tucked" => Ok(Presence::Tucked),
        "panel" => Ok(Presence::Panel),
        "window" => Ok(Presence::Window),
        other => bail!("unknown presence {other}"),
    }
}

fn parse_event(text: &str) -> Result<ShelfEvent> {
    match text {
        "click" => Ok(ShelfEvent::Click),
        "outside" => Ok(ShelfEvent::Outside),
        "escape" => Ok(ShelfEvent::Escape),
        "close" => Ok(ShelfEvent::Close),
        "expand" => Ok(ShelfEvent::Expand),
        other => bail!("unknown shelf event {other}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chat_app_sits_in_the_menu_bar_unless_a_window_is_asked() {
        assert_eq!(face(false, false, false), Face::Terminal);
        assert_eq!(face(true, false, false), Face::Window);
        assert_eq!(face(false, true, false), Face::Shelf);
        assert_eq!(face(false, false, true), Face::Shelf);
        assert_eq!(face(true, false, true), Face::Window);
        assert_eq!(face(true, true, true), Face::Window);
    }

    #[test]
    fn a_click_on_the_icon_puts_away_what_was_in_front() {
        use Presence::*;
        // The press took the focus, and that closed the panel before the release.
        assert_eq!(tap(Tucked, in_front(Tucked, Some(80)), 9000), Tucked);
        // The release came first.
        assert_eq!(tap(Panel, in_front(Panel, None), 9000), Tucked);
        // It was closed some time ago, by a click elsewhere or by esc.
        assert_eq!(tap(Tucked, in_front(Tucked, Some(5000)), 9000), Panel);
        assert_eq!(tap(Tucked, in_front(Tucked, None), 9000), Panel);
        assert_eq!(tap(Panel, false, 9000), Panel, "covered, it comes forward");
        assert_eq!(tap(Panel, true, 200), Window, "a double click");
        assert_eq!(tap(Window, true, 600), Window, "and its end");
        assert_eq!(tap(Window, in_front(Window, Some(50)), 9000), Tucked);
        assert_eq!(tap(Window, in_front(Window, Some(5000)), 9000), Window, "behind others, it comes forward");
    }

    #[test]
    fn the_menu_panel_is_the_size_of_a_menu() {
        let width = u32::from(PANEL_COLS) * crate::glyphs::CELL_W;
        let height = u32::from(PANEL_ROWS) * crate::glyphs::CELL_H;
        assert_eq!((width, height), (320, 320));
    }

    #[test]
    fn the_menu_bar_keeps_esc_and_command_w_and_q_quits() {
        use crate::input::{Key, Mods};
        let plain = Mods::default();
        let logo = Mods { logo: true, ..Mods::default() };
        assert_eq!(menu_key(Key::Esc, plain), MenuKey::Dismiss);
        assert_eq!(menu_key(Key::Char('w'), logo), MenuKey::Dismiss);
        assert_eq!(menu_key(Key::Char('q'), plain), MenuKey::Quit);
        assert_eq!(menu_key(Key::Char('q'), logo), MenuKey::Quit);
        assert_eq!(menu_key(Key::Char('j'), plain), MenuKey::Pass);
    }

    #[test]
    fn a_slow_second_click_closes_and_a_fast_one_promotes() {
        assert_eq!(advance(Presence::Tucked, ShelfEvent::Click, 0), Presence::Panel);
        assert_eq!(advance(Presence::Panel, ShelfEvent::Click, 200), Presence::Window);
        assert_eq!(advance(Presence::Panel, ShelfEvent::Click, 800), Presence::Tucked);
        assert_eq!(advance(Presence::Panel, ShelfEvent::Click, DOUBLE_CLICK_MS), Presence::Window);
        assert_eq!(
            advance(Presence::Panel, ShelfEvent::Click, DOUBLE_CLICK_MS + 1),
            Presence::Tucked
        );
        assert_eq!(advance(Presence::Panel, ShelfEvent::Outside, 10), Presence::Tucked);
        assert_eq!(advance(Presence::Panel, ShelfEvent::Escape, 10), Presence::Tucked);
        assert_eq!(advance(Presence::Window, ShelfEvent::Close, 0), Presence::Tucked);
        assert_eq!(advance(Presence::Window, ShelfEvent::Click, 0), Presence::Window);
        assert_eq!(advance(Presence::Tucked, ShelfEvent::Expand, 0), Presence::Window);
        assert_eq!(advance(Presence::Panel, ShelfEvent::Expand, 9999), Presence::Window);
        assert_eq!(advance(Presence::Window, ShelfEvent::Expand, 0), Presence::Panel);
        assert_ne!(
            advance(Presence::Panel, ShelfEvent::Click, 200),
            advance(Presence::Panel, ShelfEvent::Click, 800),
            "the double-click interval is not observed"
        );
    }
}
