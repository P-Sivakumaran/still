//! A room list and a thread. Each message is a name plus the words, and a photo or GIF carries a still.

use crate::app::App;
use crate::input::{self, Action, Focus};
use crate::parse::{self, Item, Kind};
use crate::preview::{self, ROW_COLS, ROW_ROWS, halfblock_widget};
use crate::thumbs::{Feed, Stills};
use anyhow::Result;
use std::time::Duration;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;
use ratatui_image::picker::Picker;
use ratatui_image::protocol::Protocol;

const AMBER: Color = Color::Rgb(240, 196, 72);
const CREAM: Color = Color::Rgb(232, 226, 210);
const DIM: Color = Color::Rgb(140, 124, 86);
const INK: Color = Color::Rgb(16, 14, 10);
const RULE: Color = Color::Rgb(92, 74, 32);

pub struct Screen {
    room: String,
    people: Vec<String>,
    rows: Vec<ScreenRow>,
    picker: Picker,
}

struct ScreenRow {
    event_id: String,
    name: String,
    tone: usize,
    body: String,
    reply: bool,
    marks: String,
    still: Option<Protocol>,
    alert: bool,
}

pub fn build(items: &[Item], terminal: &str, bridge_down: bool) -> Result<Screen> {
    build_media(items, terminal, bridge_down, None, &Stills::new())
}

pub fn build_media(
    items: &[Item],
    terminal: &str,
    bridge_down: bool,
    gif: Option<&image::RgbImage>,
    stills: &Stills,
) -> Result<Screen> {
    let picker = preview::picker_for(terminal);
    let room = items.first().map(|item| parse::room_title(&item.room_id)).unwrap_or_else(|| "room".to_string());
    let mut people = Vec::new();
    let mut rows = Vec::new();
    if bridge_down {
        rows.push(ScreenRow {
            event_id: String::new(),
            name: String::new(),
            tone: 0,
            body: "BRIDGE process=down".to_string(),
            reply: false,
            marks: String::new(),
            still: None,
            alert: true,
        });
    }
    let mut gave_gif = false;
    for item in items {
        let name = item.speaker();
        let tone = if let Some(index) = people.iter().position(|known| known == &name) {
            index
        } else {
            people.push(name.clone());
            people.len() - 1
        };
        let gif_frame = if item.kind == Kind::Gif && !gave_gif {
            gave_gif = true;
            gif
        } else {
            None
        };
        let still = if item.kind == Kind::Photo || item.kind == Kind::Gif {
            Some(preview::encode(
                &picker,
                preview::row_still_media(item.kind, preview::seed_of(&item.event_id), gif_frame, stills.get(&item.event_id)),
            )?)
        } else {
            None
        };
        rows.push(ScreenRow {
            event_id: item.event_id.clone(),
            name,
            tone,
            body: item.blurb(),
            reply: item.reply_to.is_some(),
            marks: reaction_marks(item),
            still,
            alert: false,
        });
    }
    Ok(Screen { room, people, rows, picker })
}

fn row_height(row: &ScreenRow) -> u16 {
    1 + if row.still.is_some() { ROW_ROWS as u16 } else { 0 }
}

impl Screen {
    fn row_at(&self, scroll: u16, local_y: u16) -> Option<u16> {
        let mut y = 0u16;
        for (index, row) in self.rows.iter().enumerate().skip(usize::from(scroll)) {
            let height = row_height(row);
            if local_y >= y && local_y < y.saturating_add(height) {
                return u16::try_from(index).ok();
            }
            y = y.saturating_add(height);
        }
        None
    }

    /// A thumbnail that arrived after the screen opened replaces that photo's gradient.
    fn land(&mut self, event_id: &str, photo: &image::RgbImage) -> Result<()> {
        if let Some(row) = self.rows.iter_mut().find(|row| row.event_id == event_id) {
            row.still = Some(preview::encode(&self.picker, preview::row_still_media(Kind::Photo, 0, None, Some(photo)))?);
        }
        Ok(())
    }
}

fn reaction_marks(item: &Item) -> String {
    item.reactions
        .iter()
        .map(|(key, count)| if *count > 1 { format!("{key} {count}") } else { key.clone() })
        .collect::<Vec<_>>()
        .join(" ")
}

fn tone_color(index: usize) -> Color {
    const PALETTE: [Color; 4] = [
        AMBER,
        Color::Rgb(120, 196, 214),
        Color::Rgb(196, 154, 214),
        Color::Rgb(140, 196, 150),
    ];
    PALETTE[index % PALETTE.len()]
}

struct Restore;

impl Drop for Restore {
    fn drop(&mut self) {
        let _ = crossterm::execute!(std::io::stdout(), crossterm::event::DisableMouseCapture, crossterm::event::DisableFocusChange, crossterm::event::DisableBracketedPaste);
        ratatui::restore();
    }
}

pub fn draw(frame: &mut Frame, screen: &Screen, scroll: u16, status: &str) {
    draw_focus(frame, screen, scroll, status, None);
}

pub fn draw_focus(frame: &mut Frame, screen: &Screen, scroll: u16, status: &str, selected: Option<usize>) {
    let chunks = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).split(frame.area());
    let columns = Layout::horizontal([Constraint::Length(18), Constraint::Min(1)]).split(chunks[0]);
    draw_rail(frame, screen, columns[0]);
    draw_thread(frame, screen, columns[1], scroll, selected);
    let footer = Paragraph::new(format!(" {status}")).style(Style::default().fg(INK).bg(AMBER));
    frame.render_widget(footer, chunks[1]);
}

fn draw_rail(frame: &mut Frame, screen: &Screen, area: Rect) {
    let block = Block::default()
        .title(Span::styled(" still ", Style::default().fg(INK).bg(AMBER).add_modifier(Modifier::BOLD)))
        .borders(Borders::ALL)
        .border_style(Style::default().fg(RULE));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let mut lines = vec![
        Line::from(Span::styled("accounts", Style::default().fg(DIM))),
    ];
    for (index, name) in screen.people.iter().enumerate() {
        lines.push(Line::from(Span::styled(format!(" {name}"), Style::default().fg(tone_color(index)))));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled("room", Style::default().fg(DIM))));
    lines.push(Line::from(Span::styled(
        format!(" {room}", room = screen.room),
        Style::default().fg(AMBER).bg(Color::Rgb(42, 34, 12)),
    )));
    frame.render_widget(Paragraph::new(lines), inner);
}

pub fn thread_inner(area: Rect) -> Rect {
    let chunks = Layout::vertical([Constraint::Min(1), Constraint::Length(1)]).split(area);
    let columns = Layout::horizontal([Constraint::Length(18), Constraint::Min(1)]).split(chunks[0]);
    Block::default().borders(Borders::ALL).inner(columns[1])
}

fn draw_thread(frame: &mut Frame, screen: &Screen, area: Rect, scroll: u16, selected: Option<usize>) {
    let title = Line::from(vec![
        Span::styled(format!(" {} ", screen.room), Style::default().fg(AMBER).add_modifier(Modifier::BOLD)),
        Span::styled(" originals on request", Style::default().fg(DIM)),
    ]);
    let block = Block::default()
        .title(title)
        .borders(Borders::ALL)
        .border_style(Style::default().fg(RULE));
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let mut y = inner.y;
    for (index, row) in screen.rows.iter().enumerate().skip(usize::from(scroll)) {
        if y >= inner.bottom() {
            break;
        }
        let line = if row.alert {
            Line::from(Span::styled(row.body.as_str(), Style::default().fg(Color::Rgb(220, 80, 70))))
        } else {
            let mut spans = vec![Span::styled(
                format!("{:<3}", row.name),
                Style::default().fg(tone_color(row.tone)),
            )];
            if row.reply {
                spans.push(Span::styled("reply  ", Style::default().fg(DIM)));
            }
            let body_style = if selected == Some(index) {
                Style::default().fg(INK).bg(AMBER)
            } else {
                Style::default().fg(CREAM)
            };
            spans.push(Span::styled(row.body.as_str(), body_style));
            if !row.marks.is_empty() {
                spans.push(Span::styled(format!("  {}", row.marks), Style::default().fg(AMBER)));
            }
            Line::from(spans)
        };
        frame.render_widget(Paragraph::new(line), Rect::new(inner.x, y, inner.width, 1));
        y = y.saturating_add(1);
        if row.still.is_some() && y.saturating_add(ROW_ROWS as u16) <= inner.bottom() {
            let x = inner.x.saturating_add(3);
            let width = ROW_COLS.min(u32::from(inner.width.saturating_sub(3))) as u16;
            if let Some(protocol) = &row.still {
                frame.render_widget(halfblock_widget(protocol), Rect::new(x, y, width, ROW_ROWS as u16));
            }
            y = y.saturating_add(ROW_ROWS as u16);
        }
    }
}

pub fn show(
    items: &[Item],
    terminal: &str,
    bridge_down: bool,
    gif: Option<&image::RgbImage>,
    stills: &Stills,
    feed: Feed,
) -> Result<()> {
    let screen = build_media(items, terminal, bridge_down, gif, stills)?;
    run_body(screen, feed)
}

/// The chat app in the terminal. It draws only when something changed.
pub fn run_app(mut app: App) -> Result<()> {
    use crossterm::event::{Event, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind};
    let mut terminal = ratatui::init();
    let _restore = Restore;
    crossterm::execute!(std::io::stdout(), crossterm::event::EnableMouseCapture, crossterm::event::EnableFocusChange, crossterm::event::EnableBracketedPaste)?;
    let mut dirty = true;
    loop {
        if dirty {
            let mut drawn = Ok(());
            terminal.draw(|frame| drawn = app.draw(frame.buffer_mut()))?;
            drawn?;
        }
        dirty = app.tick()?;
        if app.nudged() {
            // The terminal turns this into its own badge or sound.
            std::io::Write::write_all(&mut std::io::stdout(), b"\x07")?;
            std::io::Write::flush(&mut std::io::stdout())?;
        }
        if dirty || !crossterm::event::poll(app.pace())? {
            continue;
        }
        // A fast wheel sends many events. They are handled together and drawn once.
        let mut typed = Vec::new();
        while crossterm::event::poll(Duration::ZERO)? {
            dirty = true;
            match crossterm::event::read()? {
                Event::Key(key) if key.kind != KeyEventKind::Release => {
                    let mods = input::Mods {
                        ctrl: key.modifiers.contains(KeyModifiers::CONTROL),
                        alt: key.modifiers.contains(KeyModifiers::ALT),
                        logo: key.modifiers.contains(KeyModifiers::SUPER),
                        shift: key.modifiers.contains(KeyModifiers::SHIFT),
                    }
                    .without_alt_gr();
                    let Some(named) = named_key(key.code) else { continue };
                    if cfg!(target_os = "windows") && !mods.ctrl && !mods.alt && matches!(named, input::Key::Char(_) | input::Key::Space | input::Key::Enter | input::Key::Tab) {
                        typed.push((named, mods));
                    } else if letters(&mut app, &mut typed)? || app.key(named, mods)? {
                        return Ok(());
                    }
                }
                Event::Mouse(mouse) => match mouse.kind {
                    MouseEventKind::ScrollUp => app.wheel(true, mouse.column, mouse.row)?,
                    MouseEventKind::ScrollDown => app.wheel(false, mouse.column, mouse.row)?,
                    MouseEventKind::Down(MouseButton::Left) => {
                        app.click_with(mouse.column, mouse.row, mouse.modifiers.contains(KeyModifiers::SHIFT))?;
                    }
                    MouseEventKind::Drag(MouseButton::Left) => drop(app.drag(mouse.column, mouse.row)),
                    MouseEventKind::Up(MouseButton::Left) => app.release(),
                    MouseEventKind::Moved => drop(app.hover(Some((mouse.column, mouse.row)))),
                    _ => {}
                },
                Event::Paste(text) => app.paste(&text),
                Event::FocusGained => app.look(true)?,
                Event::FocusLost => app.look(false)?,
                _ => {}
            }
        }
        if letters(&mut app, &mut typed)? {
            return Ok(());
        }
    }
}

/// Windows gives a terminal program pasted text as keys, and Enter among them would send it half
/// done. More of them at once than a hand can type is a paste. Returns true when still should close.
fn letters(app: &mut App, typed: &mut Vec<(input::Key, input::Mods)>) -> Result<bool> {
    let keys = std::mem::take(typed);
    if keys.len() > 4 {
        let letter = |key: &input::Key| match key {
            input::Key::Char(c) => *c,
            input::Key::Enter => '\n',
            input::Key::Tab => '\t',
            _ => ' ',
        };
        app.paste(&keys.iter().map(|(key, _)| letter(key)).collect::<String>());
        return Ok(false);
    }
    for (key, mods) in keys {
        if app.key(key, mods)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn run_body(mut screen: Screen, mut feed: Feed) -> Result<()> {
    let mut terminal = ratatui::init();
    let _restore = Restore;
    crossterm::execute!(std::io::stdout(), crossterm::event::EnableMouseCapture)?;
    let rows = u16::try_from(screen.rows.len()).unwrap_or(u16::MAX);
    let mut focus = Focus {
        scroll: 0,
        selected: if rows == 0 { None } else { Some(0) },
    };
    let mut drag_row: Option<u16> = None;
    let status = "arrows move    wheel scrolls    click selects    q quits";
    loop {
        let scroll = focus.scroll;
        let selected = focus.selected.map(usize::from);
        terminal.draw(|frame| draw_focus(frame, &screen, scroll, status, selected))?;
        // Input is checked first, so keys still answer while stills are landing.
        if feed.live() && !crossterm::event::poll(Duration::from_millis(50))? {
            for (event_id, photo) in feed.drain() {
                screen.land(&event_id, &photo)?;
            }
            continue;
        }
        let screen = &screen;
        let (width, height) = crossterm::terminal::size().unwrap_or((80, 24));
        let area = Rect::new(0, 0, width, height);
        match crossterm::event::read()? {
            crossterm::event::Event::Key(key) if key.kind == crossterm::event::KeyEventKind::Press => {
                let mods = input::Mods {
                    ctrl: key.modifiers.contains(crossterm::event::KeyModifiers::CONTROL),
                    alt: key.modifiers.contains(crossterm::event::KeyModifiers::ALT),
                    logo: key.modifiers.contains(crossterm::event::KeyModifiers::SUPER),
                    shift: false,
                };
                let Some(named) = named_key(key.code) else { continue };
                let action = input::on_key(named, mods);
                if matches!(action, Some(Action::Quit)) {
                    break;
                }
                apply_action(screen, &mut focus, rows, area, action);
            }
            crossterm::event::Event::Mouse(mouse) => match mouse.kind {
                crossterm::event::MouseEventKind::ScrollUp => {
                    apply_action(screen, &mut focus, rows, area, Some(input::on_wheel(true)));
                }
                crossterm::event::MouseEventKind::ScrollDown => {
                    apply_action(screen, &mut focus, rows, area, Some(input::on_wheel(false)));
                }
                crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left) => {
                    drag_row = Some(mouse.row);
                    let index = clicked_row(screen, &focus, area, mouse.column, mouse.row);
                    apply_action(screen, &mut focus, rows, area, input::on_click(index));
                }
                crossterm::event::MouseEventKind::Drag(crossterm::event::MouseButton::Left) => {
                    if let Some(previous) = drag_row {
                        let delta = i32::from(mouse.row) - i32::from(previous);
                        if let Some(action) = input::on_drag(delta) {
                            drag_row = Some(mouse.row);
                            apply_action(screen, &mut focus, rows, area, Some(action));
                        }
                    }
                }
                crossterm::event::MouseEventKind::Up(crossterm::event::MouseButton::Left) => drag_row = None,
                _ => {}
            },
            _ => {}
        }
    }
    Ok(())
}

fn clicked_row(screen: &Screen, focus: &Focus, area: Rect, column: u16, row: u16) -> Option<u16> {
    let inner = thread_inner(area);
    if column >= inner.x && row >= inner.y && column < inner.right() && row < inner.bottom() {
        screen.row_at(focus.scroll, row.saturating_sub(inner.y))
    } else {
        None
    }
}

fn apply_action(screen: &Screen, focus: &mut Focus, rows: u16, area: Rect, action: Option<Action>) {
    match action {
        Some(Action::Move(motion)) => {
            let page = page_span(screen, focus.scroll, thread_inner(area).height);
            *focus = input::focus_move(*focus, rows, page, motion);
        }
        Some(Action::Select(index)) => {
            *focus = input::focus_click(*focus, index, rows);
        }
        _ => {}
    }
}

fn named_key(code: crossterm::event::KeyCode) -> Option<input::Key> {
    use crossterm::event::KeyCode;
    Some(match code {
        KeyCode::Up => input::Key::Up,
        KeyCode::Down => input::Key::Down,
        KeyCode::PageUp => input::Key::PageUp,
        KeyCode::PageDown => input::Key::PageDown,
        KeyCode::Home => input::Key::Home,
        KeyCode::End => input::Key::End,
        KeyCode::Enter => input::Key::Enter,
        KeyCode::Esc => input::Key::Esc,
        KeyCode::Tab => input::Key::Tab,
        KeyCode::Left => input::Key::Left,
        KeyCode::Right => input::Key::Right,
        KeyCode::Backspace => input::Key::Backspace,
        KeyCode::Delete => input::Key::Delete,
        KeyCode::Char(' ') => input::Key::Space,
        KeyCode::Char(ch) => input::Key::Char(ch),
        _ => return None,
    })
}

fn page_span(screen: &Screen, scroll: u16, inner_h: u16) -> u16 {
    let mut used = 0u16;
    let mut count = 0u16;
    for row in screen.rows.iter().skip(usize::from(scroll)) {
        let height = row_height(row);
        if count > 0 && used.saturating_add(height) > inner_h {
            break;
        }
        used = used.saturating_add(height);
        count = count.saturating_add(1);
        if used >= inner_h {
            break;
        }
    }
    count.max(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::fold;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;
    use serde_json::json;

    fn photo_and_text() -> Vec<Item> {
        fold(&[
            json!({
                "type": "m.room.message",
                "event_id": "$hello",
                "room_id": "!room:local",
                "sender": "@a:local",
                "origin_server_ts": 1,
                "content": {"msgtype": "m.text", "body": "hello"}
            }),
            json!({
                "type": "m.room.message",
                "event_id": "$photo",
                "room_id": "!room:local",
                "sender": "@a:local",
                "origin_server_ts": 2,
                "content": {
                    "msgtype": "m.image",
                    "body": "sunset on the roof",
                    "filename": "IMG_1.jpg",
                    "url": "mxc://local/pic"
                }
            }),
        ])
    }

    fn buffer_text(items: &[Item], height: u16) -> String {
        let screen = build(items, "halfblocks", false).unwrap();
        let backend = TestBackend::new(80, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw(frame, &screen, 0, "j/k move")).unwrap();
        terminal.backend().buffer().content().iter().map(|cell| cell.symbol()).collect()
    }

    #[test]
    fn each_message_is_its_own_row() {
        let text = buffer_text(&photo_and_text(), 24);
        assert!(text.contains("still"), "{text}");
        assert!(text.contains("hello"), "{text}");
        assert!(text.contains("sunset on the roof"), "{text}");
        let text_at = text.find("hello").unwrap();
        let photo_at = text.find("sunset on the roof").unwrap();
        assert!(text_at < photo_at, "the text row should sit above the photo row");
    }

    #[test]
    fn a_photo_row_paints_a_half_block_still_and_a_gif_stays_one_frame() {
        let items = fold(&[
            json!({
                "type": "m.room.message",
                "event_id": "$photo",
                "room_id": "!room:local",
                "sender": "@a:local",
                "origin_server_ts": 1,
                "content": {"msgtype": "m.image", "body": "pic.jpg", "url": "mxc://local/pic"}
            }),
            json!({
                "type": "m.room.message",
                "event_id": "$gif",
                "room_id": "!room:local",
                "sender": "@b:local",
                "origin_server_ts": 2,
                "content": {
                    "msgtype": "m.image",
                    "body": "party.gif",
                    "url": "mxc://local/gif",
                    "info": {"mimetype": "image/gif", "is_animated": true}
                }
            }),
        ]);
        let text = buffer_text(&items, 24);
        assert!(text.contains("pic.jpg"), "{text}");
        assert!(text.contains("party.gif"), "{text}");
        assert!(text.contains('▀'), "the photo still did not reach the screen");
        assert!(!text.contains("tick="), "the terminal row must stay a still");
    }

    #[test]
    fn a_hostile_message_cannot_reach_the_terminal() {
        let body = "hi\u{1b}]52;c;aGk=\u{7}\u{1b}[2J\u{202e}evil\u{9b}31m";
        let items = fold(&[json!({
            "type": "m.room.message", "event_id": "$x", "room_id": "!r", "sender": "@a", "origin_server_ts": 1,
            "content": {"msgtype": "m.text", "body": body}
        })]);
        for text in [buffer_text(&items, 24), crate::render(&items, "halfblocks")] {
            assert!(text.contains("evil"), "{text:?}");
            let bad = |c: char| (c.is_control() && c != '\n' && c != '\t') || c == '\u{202e}';
            assert!(!text.chars().any(bad), "{text:?}");
        }
    }

    #[test]
    fn the_first_photo_row_paints_the_downloaded_thumbnail_colors() {
        let items = photo_and_text();
        let thumb = image::RgbImage::from_pixel(26, 10, image::Rgb([30, 200, 90]));
        let green = ratatui::style::Color::Rgb(30, 200, 90);
        let green_cells = |photo: Option<&image::RgbImage>| {
            let screen = build_media(&items, "halfblocks", false, None, &crate::thumbs::first_photo(&items, photo)).unwrap();
            let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
            terminal.draw(|frame| draw(frame, &screen, 0, "j/k move")).unwrap();
            terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .filter(|cell| cell.fg == green && cell.bg == green)
                .count()
        };
        let rows = (ROW_COLS * ROW_ROWS) as usize;
        assert_eq!(green_cells(Some(&thumb)), rows);
        assert_eq!(green_cells(None), 0, "the gradient must not be thumbnail green");

        let mut screen = build(&items, "halfblocks", true).unwrap();
        screen.land("$photo", &thumb).unwrap();
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal.draw(|frame| draw(frame, &screen, 0, "j/k move")).unwrap();
        let landed = terminal.backend().buffer().content().iter().filter(|cell| cell.bg == green).count();
        assert_eq!(landed, rows, "a still that lands later must replace the gradient");
    }
}
