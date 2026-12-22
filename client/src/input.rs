//! Keyboard and mouse actions shared by the terminal and the pixel window.
//!
//! Arrows, Page Up, Page Down, Home, and End move through the thread. j and k
//! do the same as the arrows. The wheel and a drag move one row at a time.
//! Esc dismisses a panel. q quits. A click selects the row and does not open it.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
    Enter,
    Esc,
    Space,
    Tab,
    Left,
    Right,
    Backspace,
    Delete,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub logo: bool,
    pub shift: bool,
}

impl Mods {
    /// The right Alt key of many keyboards arrives on Windows as Control and Alt, and types letters such as @.
    pub fn without_alt_gr(self) -> Self {
        if cfg!(target_os = "windows") && self.ctrl && self.alt { Self { ctrl: false, alt: false, ..self } } else { self }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    Lines(i32),
    Page(i32),
    Start,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Move(Motion),
    Select(u16),
    Room(i32),
    Dismiss,
    Quit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Focus {
    pub scroll: u16,
    pub selected: Option<u16>,
}

pub fn on_key(key: Key, mods: Mods) -> Option<Action> {
    if mods.logo {
        return match key {
            Key::Char('q') | Key::Char('Q') => Some(Action::Quit),
            Key::Char('w') | Key::Char('W') => Some(Action::Dismiss),
            _ => None,
        };
    }
    if mods.alt && !mods.ctrl {
        return match key {
            Key::Up => Some(Action::Room(-1)),
            Key::Down => Some(Action::Room(1)),
            _ => None,
        };
    }
    if mods.ctrl {
        return match key {
            Key::Char('c') => Some(Action::Quit),
            _ => None,
        };
    }
    Some(match key {
        Key::Down | Key::Char('j') => Action::Move(Motion::Lines(1)),
        Key::Up | Key::Char('k') => Action::Move(Motion::Lines(-1)),
        Key::PageDown => Action::Move(Motion::Page(1)),
        Key::PageUp => Action::Move(Motion::Page(-1)),
        Key::Home => Action::Move(Motion::Start),
        Key::End => Action::Move(Motion::End),
        Key::Esc => Action::Dismiss,
        Key::Char('q') => Action::Quit,
        _ => return None,
    })
}

/// `up` is the wheel moving away from the person, toward older rows. One step is one row.
pub fn on_wheel(up: bool) -> Action {
    Action::Move(Motion::Lines(if up { -1 } else { 1 }))
}

/// The pointer moved down by `rows`. The thread follows the hand, so the selection moves the other way.
pub fn on_drag(rows_down: i32) -> Option<Action> {
    if rows_down == 0 {
        None
    } else {
        Some(Action::Move(Motion::Lines(-rows_down)))
    }
}

pub fn on_click(index: Option<u16>) -> Option<Action> {
    index.map(Action::Select)
}

pub fn focus_move(focus: Focus, rows: u16, page: u16, motion: Motion) -> Focus {
    if rows == 0 {
        return focus;
    }
    let last = rows - 1;
    let current = focus.selected.unwrap_or(focus.scroll).min(last);
    let page = page.max(1);
    let next = match motion {
        Motion::Lines(delta) => add_clamp(current, delta, last),
        Motion::Page(delta) => add_clamp(current, delta.saturating_mul(i32::from(page)), last),
        Motion::Start => 0,
        Motion::End => last,
    };
    let mut scroll = focus.scroll.min(last);
    if next < scroll {
        scroll = next;
    }
    if next >= scroll.saturating_add(page) {
        scroll = next.saturating_sub(page - 1);
    }
    Focus { scroll, selected: Some(next) }
}

pub fn focus_click(focus: Focus, index: u16, rows: u16) -> Focus {
    if rows == 0 {
        return focus;
    }
    Focus {
        scroll: focus.scroll.min(rows - 1),
        selected: Some(index.min(rows - 1)),
    }
}

fn add_clamp(current: u16, delta: i32, last: u16) -> u16 {
    let next = i32::from(current) + delta;
    if next < 0 {
        0
    } else if next > i32::from(last) {
        last
    } else {
        next as u16
    }
}

/// What a Windows text field does with a key, as the one a Mac's uses for the same thing. The key
/// that copies also moves by words there, and Home and End stay on their line.
pub fn windows_text(key: Key, mods: Mods) -> (Key, Mods) {
    let held = mods.logo || mods.ctrl;
    let alone = Mods { shift: mods.shift, ..Mods::default() };
    match key {
        Key::Left | Key::Right | Key::Backspace | Key::Delete if held && !mods.alt => (key, Mods { alt: true, ..alone }),
        Key::Home | Key::End if held && !mods.alt => (key, alone),
        Key::Home if !mods.alt => (Key::Left, Mods { logo: true, ..alone }),
        Key::End if !mods.alt => (Key::Right, Mods { logo: true, ..alone }),
        Key::Char('y') if mods.logo && !mods.alt => (key, Mods { ctrl: true, ..alone }),
        _ => (key, mods),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn down(key: Key) -> Action {
        on_key(key, Mods::default()).unwrap()
    }

    #[test]
    fn arrows_jk_and_the_wheel_move_the_same_thread() {
        let start = Focus { scroll: 0, selected: Some(0) };
        let by_arrow = focus_move(start, 20, 8, match down(Key::Down) {
            Action::Move(motion) => motion,
            other => panic!("{other:?}"),
        });
        let by_j = focus_move(start, 20, 8, match down(Key::Char('j')) {
            Action::Move(motion) => motion,
            other => panic!("{other:?}"),
        });
        assert_eq!(by_arrow.selected, Some(1));
        assert_eq!(by_j, by_arrow);
        let wheeled = focus_move(start, 20, 8, match on_wheel(false) {
            Action::Move(motion) => motion,
            other => panic!("{other:?}"),
        });
        assert_eq!(wheeled.selected, Some(1));
        let older = focus_move(wheeled, 20, 8, match on_wheel(true) {
            Action::Move(motion) => motion,
            other => panic!("{other:?}"),
        });
        assert_eq!(older.selected, Some(0));
        assert_eq!(on_drag(2), Some(Action::Move(Motion::Lines(-2))));
        assert_eq!(on_drag(0), None);
    }

    #[test]
    fn page_home_and_end_stay_inside_the_thread() {
        let start = Focus { scroll: 0, selected: Some(0) };
        let paged = focus_move(start, 30, 10, Motion::Page(1));
        assert_eq!(paged.selected, Some(10));
        let ended = focus_move(start, 30, 10, match down(Key::End) {
            Action::Move(motion) => motion,
            other => panic!("{other:?}"),
        });
        assert_eq!(ended.selected, Some(29));
        assert_eq!(ended.scroll, 20);
        let homed = focus_move(ended, 30, 10, Motion::Start);
        assert_eq!(homed.selected, Some(0));
        assert_eq!(homed.scroll, 0);
        assert_eq!(on_key(Key::Esc, Mods::default()), Some(Action::Dismiss));
        assert_eq!(on_key(Key::Char('q'), Mods::default()), Some(Action::Quit));
        assert_eq!(on_key(Key::Char('c'), Mods { ctrl: true, ..Mods::default() }), Some(Action::Quit));
        assert_eq!(on_key(Key::Char('o'), Mods::default()), None);
        assert_eq!(on_key(Key::Char('g'), Mods::default()), None);
        assert_eq!(on_key(Key::Up, Mods { alt: true, ..Mods::default() }), Some(Action::Room(-1)));
        assert_eq!(on_key(Key::Char('q'), Mods { logo: true, ..Mods::default() }), Some(Action::Quit));
        assert_eq!(on_key(Key::Char('w'), Mods { logo: true, ..Mods::default() }), Some(Action::Dismiss));
        assert_eq!(on_click(Some(4)), Some(Action::Select(4)));
        let clicked = focus_click(Focus { scroll: 2, selected: Some(2) }, 4, 30);
        assert_eq!(clicked.scroll, 2);
        assert_eq!(clicked.selected, Some(4));
    }

    #[test]
    fn windows_moves_by_words_with_control() {
        let ctrl = Mods { logo: true, ..Mods::default() };
        let (alt, none) = (Mods { alt: true, ..Mods::default() }, Mods::default());
        assert_eq!(windows_text(Key::Left, ctrl), (Key::Left, alt));
        assert_eq!(windows_text(Key::Backspace, Mods { ctrl: true, ..none }), (Key::Backspace, alt));
        assert_eq!(windows_text(Key::Home, none), (Key::Left, ctrl));
        assert_eq!(windows_text(Key::End, Mods { shift: true, ..ctrl }), (Key::End, Mods { shift: true, ..none }));
        assert_eq!(windows_text(Key::Char('c'), ctrl), (Key::Char('c'), ctrl));
    }
}
