//! A map or a PDF that fills the screen. Each picture is drawn by the helper, one at a time.

use super::*;
use crate::helper::{self, Spot, View};
use std::sync::Arc;

/// What fills the screen when it is not simply a picture.
pub(super) enum Wide {
    Map { view: View, spots: Vec<Spot> },
    /// `pages` is zero until the first one is drawn. `bytes` is empty until the file is here.
    Pages { bytes: Arc<Vec<u8>>, page: usize, pages: usize },
}

/// The turn it was asked for, the picture, and how many pages there are.
pub(super) type Drawn = (u64, std::result::Result<(RgbImage, usize), String>);

pub(super) fn is_pdf(item: &Item) -> bool {
    let named = || item.filename.as_deref().is_some_and(|name| name.to_ascii_lowercase().ends_with(".pdf"));
    item.kind == Kind::File && (item.mimetype.as_deref() == Some("application/pdf") || named())
}

impl App {
    /// Only a click or a key gets here, because a map asks whoever makes it.
    pub(super) fn open_map(&mut self, id: &str) -> bool {
        let Some(item) = self.items.iter().find(|item| item.event_id == id) else { return false };
        let (Some(view), spots) = (View::around(&item.places), item.places.clone()) else { return false };
        self.open_wide(id.to_string(), Wide::Map { view, spots });
        self.redraw_wide();
        true
    }

    pub(super) fn open_pdf(&mut self, id: String) {
        self.download(id.clone(), Arrival::Read, "Opening needs a live connection");
        let coming = self.saving.as_ref().is_some_and(|(wanted, _)| *wanted == id);
        self.open_wide(id, Wide::Pages { bytes: Arc::default(), page: 1, pages: 0 });
        if !coming {
            self.full = Some(Err("Opening needs a live connection".to_string()));
        }
    }

    fn open_wide(&mut self, id: String, wide: Wide) {
        (self.full, self.wide) = (None, Some(wide));
        self.remember_thumb(&id);
        self.viewing = Some(id);
        self.turn += 1;
    }

    /// The PDF is here, or is not.
    pub(super) fn read_pdf(&mut self, id: &str, file: std::result::Result<Vec<u8>, String>) -> String {
        if self.viewing.as_deref() == Some(id)
            && let Some(Wide::Pages { bytes, .. }) = &mut self.wide
        {
            match file {
                Ok(file) => {
                    *bytes = Arc::new(file);
                    self.redraw_wide();
                }
                Err(why) => self.full = Some(Err(why)),
            }
        }
        self.connection()
    }

    /// Asks for the picture as it should be now. While one is being drawn, the next waits for it.
    fn redraw_wide(&mut self) {
        self.turn += 1;
        if self.drawing {
            return;
        }
        let (turn, done) = (self.turn, self.drawn.0.clone());
        match &self.wide {
            Some(Wide::Map { .. }) if self.viewing.as_ref().is_some_and(|id| id.starts_with("$demo/")) => {
                // The demo connects to nothing.
                let _ = done.send((turn, Ok((crate::demo::streets(), 0))));
            }
            Some(Wide::Map { view, spots }) => {
                let (view, spots, rgb) = (*view, spots.clone(), |color| if let Color::Rgb(r, g, b) = color { [r, g, b] } else { [0; 3] });
                let (pin, edge) = (rgb(self.theme().accent), rgb(self.theme().on_accent));
                std::thread::spawn(move || done.send((turn, helper::map(view, &spots, pin, edge).map(|map| (map, 0)).map_err(|err| err.to_string()))));
            }
            Some(Wide::Pages { bytes, page, .. }) if !bytes.is_empty() => {
                let (bytes, page) = (Arc::clone(bytes), *page);
                std::thread::spawn(move || {
                    let drawn = helper::page(&bytes, page).map_err(|_| "still cannot show this PDF. s saves it".to_string());
                    done.send((turn, drawn))
                });
            }
            _ => return,
        }
        self.drawing = true;
    }

    /// Takes what the helper drew. Returns whether there was something.
    pub(super) fn gather_wide(&mut self) -> bool {
        let Ok((turn, drawn)) = self.drawn.1.try_recv() else { return false };
        self.drawing = false;
        if turn != self.turn {
            // It was moved, turned, or closed on the way.
            if self.wide.is_some() {
                self.redraw_wide();
            }
            return true;
        }
        match (drawn, &mut self.wide) {
            (Ok((image, count)), Some(Wide::Pages { pages, .. })) => {
                *pages = count;
                self.full = Some(Ok(Photo { image, bytes: Vec::new() }));
            }
            (Ok((image, _)), Some(Wide::Map { .. })) => {
                if let Some(id) = &self.viewing {
                    // The chat shows this map from now on, until it is left.
                    let small = image::imageops::thumbnail(&image, 480, 480 * image.height() / image.width());
                    self.media.insert(id.clone(), Ok(Reel::still(small)));
                    self.laid_out = 0;
                }
                self.full = Some(Ok(Photo { image, bytes: Vec::new() }));
            }
            (Err(why), Some(_)) => self.full = Some(Err(why)),
            (_, None) => {}
        }
        true
    }

    /// Keys a map or a PDF takes for itself. False leaves the key to the viewer.
    pub(super) fn wide_key(&mut self, key: Key) -> bool {
        match (&mut self.wide, key) {
            (Some(Wide::Map { view, .. }), Key::Char('+' | '=' | '-') | Key::Up | Key::Down | Key::Left | Key::Right | Key::Char('h' | 'j' | 'k' | 'l')) => {
                *view = match key {
                    Key::Char('+' | '=') => view.zoom(true),
                    Key::Char('-') => view.zoom(false),
                    Key::Up | Key::Char('k') => view.pan(0, 1),
                    Key::Down | Key::Char('j') => view.pan(0, -1),
                    Key::Left | Key::Char('h') => view.pan(-1, 0),
                    _ => view.pan(1, 0),
                };
                self.redraw_wide();
            }
            (Some(Wide::Map { .. }), Key::Char('o')) if self.viewing.as_ref().is_some_and(|id| id.starts_with("$demo/")) => {
                self.status = "demo places are not real".to_string();
            }
            (Some(Wide::Map { spots, .. }), Key::Char('o')) => {
                self.status = helper::open_maps(spots[0]).map_or_else(|err| err.to_string(), |()| concat!("opened in ", word!(maps)).to_string());
            }
            // There is no file to save.
            (Some(Wide::Map { .. }), Key::Char('s')) => {}
            (Some(Wide::Pages { page, pages, .. }), Key::Left | Key::Up | Key::Right | Key::Down | Key::Char('h' | 'j' | 'k' | 'l')) => {
                let back = matches!(key, Key::Left | Key::Up | Key::Char('h' | 'k'));
                let to = if back { page.saturating_sub(1).max(1) } else { (*page + 1).min((*pages).max(1)) };
                if std::mem::replace(page, to) != to {
                    self.redraw_wide();
                }
            }
            (Some(Wide::Pages { bytes, .. }), Key::Char('s')) => {
                let bytes = Arc::clone(bytes);
                let item = self.items.iter().find(|item| Some(&item.event_id) == self.viewing.as_ref());
                if let Some(item) = item.filter(|_| !bytes.is_empty()) {
                    self.status = match files::keep(&files::downloads(), &file_name(item), &bytes) {
                        Ok(path) => format!("saved {}", one_line(&path.file_name().unwrap_or_default().to_string_lossy())),
                        Err(err) => format!("not saved: {err}"),
                    };
                }
            }
            _ => return false,
        }
        true
    }

    /// The words on the bottom line of a map or PDF, each with its key. Empty for a photo.
    pub(super) fn wide_choices(&self) -> Vec<(&'static str, Key)> {
        match &self.wide {
            Some(Wide::Map { .. }) => vec![(" - ", Key::Char('-')), (" + ", Key::Char('+')), (concat!(" o ", word!(maps), " "), Key::Char('o')), (" esc ", Key::Esc)],
            Some(Wide::Pages { .. }) => vec![(" < ", Key::Left), (" > ", Key::Right), (" s save ", Key::Char('s')), (" esc ", Key::Esc)],
            None => Vec::new(),
        }
    }

    /// A click on the map itself moves toward that side. One near the middle goes closer.
    pub(super) fn wide_click(&mut self, x: u16, y: u16) -> bool {
        let Some(placed) = self.placed.first().filter(|_| matches!(self.wide, Some(Wide::Map { .. }))) else { return false };
        let side = |at: f64| if at < 0.25 { -1 } else if at > 0.75 { 1 } else { 0 };
        let across = (f64::from(x) - f64::from(placed.x)) / f64::from(placed.cols);
        let down = (f64::from(y) - f64::from(placed.top)) / f64::from(placed.rows);
        if !(0.0..1.0).contains(&across) || !(0.0..1.0).contains(&down) {
            return false;
        }
        if let Some(Wide::Map { view, .. }) = &mut self.wide {
            *view = match (side(across), side(down)) {
                (0, 0) => view.zoom(true),
                (east, south) => view.pan(east, -south),
            };
        }
        self.redraw_wide();
        true
    }
}
