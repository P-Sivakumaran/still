//! The chat app in a resizable pixel window. It paints only when something changed.

use crate::app::{App, Wish};
use crate::glyphs::{self, CELL_H, CELL_W};
use crate::input::{Key, Mods};
use crate::place::{self, Place};
use crate::shelf::{self, MenuKey, Presence, ShelfEvent, PANEL_COLS, PANEL_ROWS};
use crate::shelf_host::{self, named_winit};
use anyhow::{bail, Context, Result};
use std::num::NonZeroU32;
use std::process::{Child, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::application::ApplicationHandler;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{MouseButton as TrayButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use winit::dpi::{LogicalPosition, LogicalSize, PhysicalPosition, PhysicalSize, Position, Size};
use winit::event::{ElementState, Ime, MouseButton, MouseScrollDelta, StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, OwnedDisplayHandle};
use winit::keyboard::{Key as WinitKey, ModifiersState, NamedKey};
use winit::window::{CursorIcon, ResizeDirection, UserAttentionType, Window, WindowId, WindowLevel};

/// A place is saved once the hand has stopped, not for every step of a drag.
const SETTLED: Duration = Duration::from_millis(400);

/// The keys held down, by what they do. On Windows, Control does what Command does on a Mac.
fn held(state: ModifiersState) -> Mods {
    let mods = Mods { ctrl: state.control_key(), alt: state.alt_key(), logo: state.super_key(), shift: state.shift_key() }.without_alt_gr();
    if cfg!(target_os = "windows") { Mods { ctrl: false, logo: mods.ctrl, ..mods } } else { mods }
}

/// How many of a screen's pixels one point is. Every place and size here is in points.
/// Windows lays out screens of different scales side by side in pixels, so there a point is one.
fn point(scale: f64) -> f64 {
    if cfg!(target_os = "windows") { 1.0 } else { scale }
}

/// How much larger things are made for a screen, where a point is not larger by itself.
fn enlarged(scale: f64) -> f64 {
    if cfg!(target_os = "windows") { scale.round().max(1.0) } else { 1.0 }
}

fn position(x: i32, y: i32) -> Position {
    if cfg!(target_os = "windows") { PhysicalPosition::new(x, y).into() } else { LogicalPosition::new(x, y).into() }
}

fn area(w: i32, h: i32) -> Size {
    if cfg!(target_os = "windows") { PhysicalSize::new(w, h).into() } else { LogicalSize::new(w, h).into() }
}

/// So many letters across and down, at normal text size, and never larger than the main screen.
fn letters(event_loop: &ActiveEventLoop, cols: u32, rows: u32) -> (i32, i32) {
    let grown = enlarged(shelf_host::display_metrics(event_loop).0);
    let most = shelf_host::screens(event_loop).first().filter(|_| cfg!(target_os = "windows")).map_or((i32::MAX, i32::MAX), |screen| (screen.w * 9 / 10, screen.h * 9 / 10));
    let side = |cells: u32, size: u32| (f64::from(cells * size) * grown) as i32;
    (side(cols, CELL_W).min(most.0), side(rows, CELL_H).min(most.1))
}

struct Host {
    app: App,
    window: Option<Arc<Window>>,
    surface: Option<softbuffer::Surface<OwnedDisplayHandle, Arc<Window>>>,
    /// Screen pixels per font pixel.
    scale: u32,
    mods: Mods,
    cursor: (u16, u16),
    wheel: f64,
    badge: i64,
    failed: Option<anyhow::Error>,
}

/// Updates from a terminal, and waits.
pub fn start_update() -> Result<()> {
    let status = crate::os::updater(None)?.stdin(Stdio::null()).status().context("start update")?;
    if status.success() {
        Ok(())
    } else {
        bail!("update failed");
    }
}

pub fn run(app: App) -> Result<()> {
    #[cfg(target_os = "macos")]
    shelf_host::install_icon();
    let event_loop = EventLoop::new()?;
    let mut host = Host {
        app,
        window: None,
        surface: None,
        scale: 1,
        mods: Mods::default(),
        cursor: (0, 0),
        wheel: 0.0,
        badge: 0,
        failed: None,
    };
    event_loop.run_app(&mut host)?;
    host.failed.map_or(Ok(()), Err)
}

impl Host {
    fn open(&mut self, event_loop: &ActiveEventLoop) -> Result<()> {
        let ((w, h), (least_w, least_h)) = (letters(event_loop, 120, 42), letters(event_loop, 40, 12));
        let attributes = Window::default_attributes()
            .with_title("still")
            .with_window_icon(shelf_host::window_icon())
            .with_inner_size(area(w, h))
            .with_min_inner_size(area(least_w, least_h));
        let window = Arc::new(event_loop.create_window(attributes)?);
        #[cfg(target_os = "macos")]
        crate::shelf_host::set_dock(true);
        self.scale = window.scale_factor().round().max(1.0) as u32;
        let failed = |err| anyhow::anyhow!("window surface: {err}");
        let context = softbuffer::Context::new(event_loop.owned_display_handle()).map_err(failed)?;
        self.surface = Some(softbuffer::Surface::new(&context, Arc::clone(&window)).map_err(failed)?);
        // Accents, and languages typed with an input method, arrive as finished text.
        window.set_ime_allowed(true);
        window.set_content_protected(self.app.unseen());
        window.focus_window();
        window.request_redraw();
        self.window = Some(window);
        Ok(())
    }

    fn paint(&mut self) -> Result<()> {
        paint(&mut self.app, self.window.as_ref(), self.surface.as_mut(), self.scale)
    }

    /// Returns true when the window should close.
    fn handle(&mut self, event: WindowEvent) -> Result<bool> {
        match event {
            WindowEvent::CloseRequested => return Ok(true),
            WindowEvent::RedrawRequested => {
                self.paint()?;
                return Ok(false);
            }
            WindowEvent::ModifiersChanged(mods) => {
                self.mods = held(mods.state());
                return Ok(false);
            }
            WindowEvent::CursorMoved { position: PhysicalPosition { x, y }, .. } => {
                let cell = |at: f64, size: u32| (at.max(0.0) / f64::from(size * self.scale)) as u16;
                self.cursor = (cell(x, CELL_W), cell(y, CELL_H));
                if self.app.hover(Some(self.cursor)) | self.app.drag(self.cursor.0, self.cursor.1) {
                    self.redraw();
                }
                return Ok(false);
            }
            WindowEvent::CursorLeft { .. } => drop(self.app.hover(None)),
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => self.scale = scale_factor.round().max(1.0) as u32,
            WindowEvent::Resized(_) => {}
            WindowEvent::Focused(focused) => self.app.look(focused)?,
            WindowEvent::Ime(Ime::Commit(text)) => self.app.paste(&text),
            WindowEvent::DroppedFile(path) => self.app.drop_file(&path),
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                if event.repeat && event.logical_key == WinitKey::Named(NamedKey::Enter) {
                    return Ok(false);
                }
                let Some(key) = named_winit(&event.logical_key) else { return Ok(false) };
                match key {
                    Key::Char('=' | '+') if self.mods.logo => self.scale = (self.scale + 1).min(8),
                    Key::Char('-') if self.mods.logo => self.scale = (self.scale - 1).max(1),
                    _ => {
                        let leave = self.app.key(key, self.mods)?;
                        if let Some(window) = &self.window {
                            window.set_content_protected(self.app.unseen());
                        }
                        self.redraw();
                        return Ok(leave);
                    }
                }
            }
            WindowEvent::MouseInput { state: ElementState::Released, button: MouseButton::Left, .. } => {
                self.app.release();
                return Ok(false);
            }
            WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Left, .. } => {
                self.app.click_with(self.cursor.0, self.cursor.1, self.mods.shift)?;
                if let Some(window) = &self.window {
                    window.set_content_protected(self.app.unseen());
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                // One step per two text lines of trackpad travel, because the app moves several lines a step.
                self.wheel += match delta {
                    MouseScrollDelta::LineDelta(_, lines) => f64::from(lines),
                    MouseScrollDelta::PixelDelta(by) => by.y / f64::from(2 * CELL_H * self.scale),
                };
                while self.wheel.abs() >= 1.0 {
                    self.app.wheel(self.wheel > 0.0, self.cursor.0, self.cursor.1)?;
                    self.wheel -= self.wheel.signum();
                }
            }
            _ => return Ok(false),
        }
        self.redraw();
        Ok(false)
    }

    fn redraw(&self) {
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    fn stop(&mut self, event_loop: &ActiveEventLoop, err: anyhow::Error) {
        self.failed = Some(err);
        event_loop.exit();
    }
}

impl ApplicationHandler for Host {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_none()
            && let Err(err) = self.open(event_loop).context("open the window")
        {
            self.stop(event_loop, err);
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now() + self.app.pace()));
    }

    fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: StartCause) {
        if !matches!(cause, StartCause::ResumeTimeReached { .. }) {
            return;
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now() + self.app.pace()));
        match self.app.tick() {
            Ok(true) => self.redraw(),
            Ok(false) => {}
            Err(err) => self.stop(event_loop, err),
        }
        if self.app.nudged()
            && let Some(window) = &self.window
        {
            // One bounce in the Dock, or a flash. No banner, because the system would keep a copy of who wrote.
            window.request_user_attention(Some(UserAttentionType::Informational));
        }
        if self.badge != self.app.badge() {
            self.badge = self.app.badge();
            shelf_host::count(self.badge, None, self.window.as_deref());
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _: WindowId, event: WindowEvent) {
        match self.handle(event) {
            Ok(true) => event_loop.exit(),
            Ok(false) => {}
            Err(err) => self.stop(event_loop, err),
        }
    }
}

/// Draws the app into a window, as many cells as fit. Photos use the screen's own pixels.
fn paint(
    app: &mut App,
    window: Option<&Arc<Window>>,
    surface: Option<&mut softbuffer::Surface<OwnedDisplayHandle, Arc<Window>>>,
    scale: u32,
) -> Result<()> {
    let (Some(window), Some(surface)) = (window, surface) else { return Ok(()) };
    let size = window.inner_size();
    let (Some(width), Some(height)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else { return Ok(()) };
    let cells = |pixels: u32, cell: u32| (pixels / (cell * scale)).clamp(1, 1000) as u16;
    let sharp = app.sharp() && scale > 1;
    let draw = if sharp { glyphs::cells } else { glyphs::snapshot };
    let image = draw(app, cells(size.width, CELL_W), cells(size.height, CELL_H))?;
    let failed = |err| anyhow::anyhow!("window surface: {err}");
    surface.resize(width, height).map_err(failed)?;
    let mut buffer = surface.buffer_mut().map_err(failed)?;
    let wide = size.width as usize;
    let ratatui::style::Color::Rgb(r, g, b) = app.theme().ink else { unreachable!("themes are rgb") };
    buffer.fill(u32::from_be_bytes([0, r, g, b]));
    let each = scale as usize;
    for (y, row) in image.as_raw().chunks_exact(image.width() as usize * 3).enumerate() {
        let start = y * each * wide;
        let line = &mut buffer[start..start + wide];
        for (spot, pixel) in line.chunks_exact_mut(each).zip(row.chunks_exact(3)) {
            spot.fill(u32::from(pixel[0]) << 16 | u32::from(pixel[1]) << 8 | u32::from(pixel[2]));
        }
        for copy in 1..each {
            buffer.copy_within(start..start + wide, start + copy * wide);
        }
    }
    if sharp {
        glyphs::photos(app, scale, &mut |x, y, [r, g, b]| {
            buffer[y as usize * wide + x as usize] = u32::from_be_bytes([0, r, g, b]);
        });
    }
    buffer.present().map_err(failed)
}

enum UserEvent {
    Tray(TrayIconEvent),
    Menu(MenuEvent),
    /// still was opened again while it was open.
    #[cfg(target_os = "windows")]
    Again,
}

/// The parts of the icon's menu that change.
struct MenuParts {
    status: MenuItem,
    write: MenuItem,
    expand: MenuItem,
    hide: CheckMenuItem,
    top: CheckMenuItem,
    panel: Submenu,
    sizes: Vec<CheckMenuItem>,
    update: MenuItem,
}

fn tray_menu() -> tray_icon::menu::Result<(Menu, MenuParts)> {
    let item = |id: &str, text: &str| MenuItem::with_id(id, text, true, None);
    let check = |id: &str, text: &str| CheckMenuItem::with_id(id, text, true, false, None);
    let parts = MenuParts {
        status: item("status", ""),
        write: item("write", "New message"),
        expand: item("expand", ""),
        hide: check("hide", "Hide messages"),
        top: check("top", "Keep on top"),
        panel: Submenu::new("Panel size", true),
        sizes: place::SIZES.iter().map(|(name, ..)| check(name, &format!("{}{}", name[..1].to_uppercase(), &name[1..]))).collect(),
        update: item("update", ""),
    };
    for size in &parts.sizes {
        parts.panel.append(size)?;
    }
    let text = Submenu::with_items("Text size", true, &[&item("bigger", "Bigger"), &item("smaller", "Smaller"), &item("normal", "Normal")])?;
    let line = PredefinedMenuItem::separator;
    let menu = Menu::with_items(&[
        &parts.status,
        &line(),
        &parts.write,
        &parts.expand,
        &line(),
        &parts.hide,
        &parts.top,
        &text,
        &parts.panel,
        &item("home", "Reset size and position"),
        &line(),
        &item("settings", "Settings"),
        &parts.update,
        &item("quit", "Quit still"),
    ])?;
    Ok((menu, parts))
}

struct MenuHost {
    parts: Option<MenuParts>,
    /// The update being built. Only one at a time.
    updating: Option<Child>,
    app: App,
    presence: Presence,
    opened_at: Option<Instant>,
    window: Option<Arc<Window>>,
    surface: Option<softbuffer::Surface<OwnedDisplayHandle, Arc<Window>>>,
    scale: u32,
    mods: Mods,
    cursor: (u16, u16),
    /// The same, in pixels.
    pointer: PhysicalPosition<f64>,
    wheel: f64,
    badge: i64,
    failed: Option<anyhow::Error>,
    tray: Option<TrayIcon>,
    /// The icon the panel was last put under.
    anchor: Option<Place>,
    /// When this window lost the focus, until it has it again.
    lost: Option<Instant>,
    /// Whether still was in front when the icon was pressed.
    pressed: Option<bool>,
    /// The icon as it was clicked, when that is not where macOS says it is.
    clicked: Option<Place>,
    /// Where the icon was a moment ago.
    icon: Option<Place>,
    defer_outside: bool,
    /// When a click outside last put the panel away.
    left: Option<Instant>,
    /// The panel was moved, so it stays where it is and open until it is put away.
    loose: bool,
    /// A drag of the panel has begun. Its first move makes it loose.
    dragged: bool,
    /// The last press on the top line, for a double click.
    gripped: Option<Instant>,
    /// When a person last moved or resized it, until that is saved.
    moved: Option<Instant>,
    /// When this window was made. macOS moves and sizes a new one by itself.
    spawned: Instant,
    /// Added to the screen's own scale.
    zoom: i32,
}

pub fn run_menu(app: App) -> Result<()> {
    #[cfg(target_os = "macos")]
    shelf_host::install_icon();
    let mut builder = EventLoop::<UserEvent>::with_user_event();
    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
        builder.with_activation_policy(ActivationPolicy::Accessory);
    }
    let event_loop = builder.build().map_err(|err| anyhow::anyhow!("{}: {err}", word!(tray)))?;
    let proxy = event_loop.create_proxy();
    TrayIconEvent::set_event_handler(Some(move |event| {
        let _ = proxy.send_event(UserEvent::Tray(event));
    }));
    let proxy = event_loop.create_proxy();
    MenuEvent::set_event_handler(Some(Arc::new(move |event| {
        let _ = proxy.send_event(UserEvent::Menu(event));
    })));
    #[cfg(target_os = "windows")]
    {
        let proxy = event_loop.create_proxy();
        crate::os::when_opened_again(move || {
            let _ = proxy.send_event(UserEvent::Again);
        });
    }
    let mut app = app;
    app.look(false)?;
    let loose = app.setting("panel-loose")?.as_deref() == Some("yes");
    app.in_panel(true);
    let mut host = MenuHost {
        parts: None,
        updating: None,
        app,
        loose,
        zoom: 0,
        spawned: Instant::now(),
        dragged: false,
        gripped: None,
        moved: None,
        presence: Presence::Tucked,
        opened_at: None,
        window: None,
        surface: None,
        scale: 1,
        mods: Mods::default(),
        cursor: (0, 0),
        pointer: PhysicalPosition::new(0.0, 0.0),
        wheel: 0.0,
        badge: 0,
        failed: None,
        tray: None,
        anchor: None,
        icon: None,
        clicked: None,
        lost: None,
        pressed: None,
        defer_outside: true,
        left: None,
    };
    event_loop.run_app(&mut host)?;
    host.failed.map_or(Ok(()), Err)
}

impl MenuHost {
    fn stop(&mut self, event_loop: &ActiveEventLoop, err: anyhow::Error) {
        self.failed = Some(err);
        event_loop.exit();
    }

    fn tray(&mut self) -> Result<TrayIcon> {
        let (menu, parts) = tray_menu().map_err(|err| anyhow::anyhow!("{}: {err}", word!(tray)))?;
        self.parts = Some(parts);
        self.refresh_menu()?;
        let mut builder = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("still")
            .with_menu_on_left_click(false);
        #[cfg(target_os = "macos")]
        {
            builder = builder.with_icon_templated(shelf_host::mark_icon(true)?);
        }
        #[cfg(not(target_os = "macos"))]
        {
            builder = builder.with_icon(shelf_host::mark_icon(false)?);
        }
        builder.build().map_err(|err| anyhow::anyhow!("{}: {err}", word!(tray)))
    }

    /// The name this face's settings start with.
    fn face(&self) -> &'static str {
        if self.presence == Presence::Window { "window" } else { "panel" }
    }

    fn saved(&self) -> Result<Option<Place>> {
        Ok(self.app.setting(&format!("{}-place", self.face()))?.as_deref().and_then(Place::parse))
    }

    /// Where it is now. The size is without a title bar.
    fn here(&self) -> Option<Place> {
        let window = self.window.as_ref().filter(|window| window.fullscreen().is_none())?;
        let at = window.outer_position().ok()?.to_logical::<i32>(point(window.scale_factor()));
        let size = window.inner_size().to_logical::<i32>(point(window.scale_factor()));
        Some(Place { x: at.x, y: at.y, w: size.width, h: size.height })
    }

    fn save_place(&mut self) -> Result<()> {
        if self.moved.take().is_some()
            && let Some(place) = self.here()
        {
            if self.presence == Presence::Panel {
                let was = self.saved()?.map_or_else(|| self.first_size(), |was| (was.w, was.h));
                if was != (place.w, place.h) {
                    self.app.keep_setting("panel-size", "custom")?;
                }
            }
            self.app.keep_setting(&format!("{}-place", self.face()), &place.to_string())?;
            self.app.keep_setting("panel-loose", if self.loose { "yes" } else { "no" })?;
        }
        Ok(())
    }

    /// Moves between the panel and the window. The chat and the words being written stay.
    fn expand(&mut self, event_loop: &ActiveEventLoop) -> Result<()> {
        self.save_place()?;
        self.presence = shelf::advance(self.presence, ShelfEvent::Expand, 0);
        self.apply(event_loop)
    }

    /// Forgets where it was put, and its size.
    fn go_home(&mut self, event_loop: &ActiveEventLoop) -> Result<()> {
        self.moved = None;
        self.app.keep_setting(&format!("{}-place", self.face()), "")?;
        if self.presence != Presence::Window {
            self.loose = false;
            self.app.keep_setting("panel-size", "")?;
            self.app.keep_setting("panel-loose", "no")?;
        }
        if self.presence == Presence::Tucked { Ok(()) } else { self.apply(event_loop) }
    }

    fn go_to_spot(&mut self, event_loop: &ActiveEventLoop, spot: u32) {
        let Some(here) = self.here() else { return };
        let Some(window) = &self.window else { return };
        let outer = window.outer_size().to_logical::<i32>(point(window.scale_factor()));
        let whole = Place { w: outer.width, h: outer.height, ..here };
        let Some(screen) = whole.screen(&shelf_host::screens(event_loop)) else { return };
        let to = whole.at_spot(spot, screen);
        window.set_outer_position(position(to.x, to.y));
        self.loose |= self.presence == Presence::Panel;
        self.moved = Some(Instant::now());
    }

    fn on_top(&self) -> Result<bool> {
        let kept = self.app.setting(&format!("{}-top", self.face()))?;
        Ok(kept.map_or(self.presence == Presence::Panel, |kept| kept == "yes"))
    }

    /// A panel under the icon is always on top. One that was moved has a choice, like the window.
    fn set_level(&self) -> Result<()> {
        if let Some(window) = &self.window {
            let top = self.on_top()? || (self.presence == Presence::Panel && !self.loose);
            window.set_window_level(if top { WindowLevel::AlwaysOnTop } else { WindowLevel::Normal });
        }
        Ok(())
    }

    fn set_scale(&mut self) {
        if let Some(window) = &self.window {
            self.scale = (window.scale_factor().round() as i32 + self.zoom).clamp(1, 8) as u32;
        }
    }

    /// Opens the panel if nothing is open.
    fn show(&mut self, event_loop: &ActiveEventLoop) -> Result<()> {
        if self.presence == Presence::Tucked {
            self.presence = Presence::Panel;
            self.opened_at = Some(Instant::now());
            self.apply(event_loop)?;
        }
        if let Some(window) = &self.window {
            // One in the Dock cannot take the focus.
            if window.is_minimized() == Some(true) {
                window.set_minimized(false);
            }
            window.focus_window();
            window.request_redraw();
        }
        Ok(())
    }

    /// Makes the icon's menu say what is true now.
    fn refresh_menu(&self) -> Result<()> {
        let Some(parts) = &self.parts else { return Ok(()) };
        let window = self.presence == Presence::Window;
        let (status, does) = self.app.menu_status();
        parts.status.set_text(status);
        parts.status.set_enabled(does);
        parts.write.set_enabled(self.app.can_write());
        parts.expand.set_text(if window { concat!("Back to the ", word!(tray)) } else { "Open in a window" });
        parts.hide.set_checked(self.app.covered());
        // Under the icon, the panel is always on top.
        let free = window || self.loose;
        parts.top.set_enabled(free);
        parts.top.set_checked(!free || self.on_top()?);
        parts.panel.set_enabled(!window);
        let name = self.app.panel_size()?;
        for (size, part) in place::SIZES.iter().zip(&parts.sizes) {
            part.set_checked(size.0 == name);
        }
        parts.update.set_text(if self.updating.is_some() { "Updating..." } else { "Update still" });
        parts.update.set_enabled(self.updating.is_none());
        Ok(())
    }

    /// Does what was picked in the icon's menu.
    fn choose(&mut self, event_loop: &ActiveEventLoop, id: &str) -> Result<()> {
        match id {
            "status" => {
                if self.app.fix_status() {
                    self.show(event_loop)?;
                }
            }
            "write" => {
                self.show(event_loop)?;
                self.app.new_message();
            }
            "expand" => self.expand(event_loop)?,
            "hide" => self.app.blink()?,
            "top" => self.flip_top()?,
            "bigger" | "smaller" | "normal" => {
                // Open, so the change can be seen.
                self.show(event_loop)?;
                let by = match id {
                    "bigger" => 1,
                    "smaller" => -1,
                    _ => -self.zoom,
                };
                self.resize_text(event_loop, by)?;
            }
            "home" => self.go_home(event_loop)?,
            "settings" => {
                self.show(event_loop)?;
                self.app.open_settings();
            }
            "update" => {
                if self.app.may_update() {
                    self.update();
                } else {
                    // Opening the panel does not close the question.
                    self.show(event_loop)?;
                }
            }
            "quit" => {
                if self.app.may_quit() {
                    event_loop.exit();
                } else {
                    self.show(event_loop)?;
                }
            }
            size => {
                if let Some(at) = place::SIZES.iter().position(|known| known.0 == size) {
                    self.show(event_loop)?;
                    self.set_size(event_loop, at)?;
                }
            }
        }
        if let Some(window) = &self.window {
            window.set_content_protected(self.app.unseen());
            window.request_redraw();
        }
        Ok(())
    }

    fn update(&mut self) {
        if self.updating.is_some() {
            return;
        }
        let begin = || -> Result<Child> {
            let mut script = crate::os::updater(Some(std::process::id()))?;
            script.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
            // It goes on when this copy quits.
            #[cfg(unix)]
            std::os::unix::process::CommandExt::process_group(&mut script, 0);
            script.spawn().context("start update")
        };
        match begin() {
            Ok(child) => {
                self.updating = Some(child);
                self.app.set_status("updating. still will restart".to_string());
            }
            Err(err) => self.app.set_status(format!("update: {err}")),
        }
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    /// Does what the settings screen asked of the window.
    fn grant(&mut self, event_loop: &ActiveEventLoop) -> Result<()> {
        match self.app.wish() {
            Some(Wish::Size(by)) => self.resize_text(event_loop, by),
            Some(Wish::Panel(by)) => self.next_size(event_loop, by),
            Some(Wish::Top) => self.flip_top(),
            Some(Wish::Home) => self.go_home(event_loop),
            Some(Wish::Update) => {
                self.update();
                Ok(())
            }
            None => Ok(()),
        }
    }

    fn flip_top(&mut self) -> Result<()> {
        if self.presence == Presence::Panel && !self.loose {
            self.app.set_status("move the panel first".to_string());
            return Ok(());
        }
        let top = !self.on_top()?;
        self.app.keep_setting(&format!("{}-top", self.face()), if top { "yes" } else { "no" })?;
        self.app.set_status(if top { "stays on top" } else { "can be covered" }.to_string());
        self.set_level()
    }

    /// The screen's own scale.
    fn own(&self) -> i32 {
        self.window.as_ref().map_or(1, |window| window.scale_factor().round() as i32)
    }

    /// One of the panel's sizes, with room for its text.
    fn sized(&self, at: usize) -> (i32, i32) {
        let grown = place::growth(self.own(), self.zoom) * enlarged(f64::from(self.own()));
        let (_, w, h) = place::SIZES[at];
        ((f64::from(w) * grown) as i32, (f64::from(h) * grown) as i32)
    }

    /// The smallest panel.
    fn first_size(&self) -> (i32, i32) {
        self.sized(0)
    }

    /// Bigger text in the panel makes the panel bigger, so as much of the chat still fits.
    fn resize_text(&mut self, event_loop: &ActiveEventLoop, by: i32) -> Result<()> {
        let own = self.own();
        let zoom = (own + self.zoom + by).clamp(1, 8) - own;
        if self.presence == Presence::Panel
            && let Some(here) = self.here()
        {
            let was = std::mem::replace(&mut self.zoom, zoom);
            let least = self.first_size();
            if by > 0 && here.screen(&shelf_host::screens(event_loop)).is_some_and(|screen| least.0 > screen.w || least.1 > screen.h) {
                self.zoom = was;
                self.app.set_status("no room for bigger text".to_string());
                return Ok(());
            }
            let grown = place::growth(own, zoom) / place::growth(own, was);
            let side = |side: i32| (f64::from(side) * grown).round() as i32;
            self.resize_panel(event_loop, here, (side(here.w), side(here.h)))?;
        }
        self.zoom = zoom;
        self.app.keep_setting(&format!("{}-zoom", self.face()), &zoom.to_string())?;
        self.set_scale();
        Ok(())
    }

    fn next_size(&mut self, event_loop: &ActiveEventLoop, by: i32) -> Result<()> {
        let name = self.app.panel_size()?;
        let count = place::SIZES.len() as i32;
        let next = place::SIZES.iter().position(|size| size.0 == name).map_or(0, |at| (at as i32 + by).rem_euclid(count));
        self.set_size(event_loop, next as usize)
    }

    fn set_size(&mut self, event_loop: &ActiveEventLoop, at: usize) -> Result<()> {
        let Some(here) = self.here().filter(|_| self.presence == Presence::Panel) else { return Ok(()) };
        self.resize_panel(event_loop, here, self.sized(at))?;
        self.app.keep_setting("panel-size", place::SIZES[at].0)
    }

    /// Sizes the open panel, keeps all of it on the screen, and remembers it.
    fn resize_panel(&mut self, event_loop: &ActiveEventLoop, here: Place, size: (i32, i32)) -> Result<()> {
        let Some(screen) = here.screen(&shelf_host::screens(event_loop)) else { return Ok(()) };
        let to = here.sized(size, screen);
        if let Some(window) = &self.window {
            let _ = window.request_inner_size(area(to.w, to.h));
            window.set_outer_position(position(to.x, to.y));
        }
        self.app.keep_setting("panel-place", &to.to_string())?;
        if !self.loose {
            self.dock(event_loop, (to.w, to.h));
        }
        Ok(())
    }

    /// Puts a panel of this size under the icon.
    fn dock(&mut self, event_loop: &ActiveEventLoop, (w, h): (i32, i32)) {
        if let Some(window) = &self.window
            && let Some(icon) = self.tray.as_ref().and_then(|tray| shelf_host::icon_place(tray, event_loop))
        {
            let to = Place { x: 0, y: 0, w, h }.under(self.clicked.unwrap_or(icon), &shelf_host::screens(event_loop));
            window.set_outer_position(position(to.x, to.y));
            self.anchor = Some(icon);
            // This move is not a person's.
            self.dragged = false;
        }
    }

    /// Keeps an open panel under its icon when other icons, or the unread count, push it along.
    fn follow(&mut self, event_loop: &ActiveEventLoop) {
        if self.presence != Presence::Panel || self.loose || self.clicked.is_some() {
            return;
        }
        let icon = self.tray.as_ref().and_then(|tray| shelf_host::icon_place(tray, event_loop));
        // macOS tells its new width before its new place, so it has to be still first.
        if std::mem::replace(&mut self.icon, icon) != icon {
            return;
        }
        // Only sideways. A menu bar that hides itself also takes the icon up.
        let side = |icon: Option<Place>| icon.map(|icon| (icon.x, icon.w));
        if icon.is_some()
            && side(icon) != side(self.anchor)
            && let Some(here) = self.here()
        {
            self.dock(event_loop, (here.w, here.h));
        }
    }

    /// Command keys that move or size the window. Returns whether `key` was one.
    fn place_key(&mut self, event_loop: &ActiveEventLoop, key: Key) -> Result<bool> {
        if !self.mods.logo || self.mods.ctrl || self.mods.alt {
            return Ok(false);
        }
        match key {
            Key::Enter => self.expand(event_loop)?,
            Key::Char('0') => self.go_home(event_loop)?,
            Key::Char(spot @ '1'..='9') => self.go_to_spot(event_loop, spot as u32 - '0' as u32),
            Key::Char('t') => self.flip_top()?,
            Key::Char('=' | '+') => self.resize_text(event_loop, 1)?,
            Key::Char('-') => self.resize_text(event_loop, -1)?,
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// The edge of the panel the pointer is on. Windows gives a window without a frame no edges to drag.
    fn edge(&self) -> Option<ResizeDirection> {
        let window = self.window.as_ref().filter(|_| cfg!(target_os = "windows") && self.presence == Presence::Panel)?;
        let (size, near) = (window.inner_size(), 5.0 * f64::from(self.scale));
        let side = |at: f64, long: u32| if at < near { -1 } else { i32::from(at >= f64::from(long) - near) };
        Some(match (side(self.pointer.x, size.width), side(self.pointer.y, size.height)) {
            (-1, -1) => ResizeDirection::NorthWest,
            (0, -1) => ResizeDirection::North,
            (1, -1) => ResizeDirection::NorthEast,
            (-1, 0) => ResizeDirection::West,
            (1, 0) => ResizeDirection::East,
            (-1, 1) => ResizeDirection::SouthWest,
            (0, 1) => ResizeDirection::South,
            (1, 1) => ResizeDirection::SouthEast,
            _ => return None,
        })
    }

    /// A press that moves the panel, not the chat. Returns whether it was one.
    fn grab(&mut self, event_loop: &ActiveEventLoop) -> Result<bool> {
        if let (Some(edge), Some(window)) = (self.edge(), &self.window) {
            let _ = window.drag_resize_window(edge);
            return Ok(true);
        }
        let top = self.presence == Presence::Panel && self.app.grip(self.cursor.0, self.cursor.1);
        if !top && !self.mods.logo {
            return Ok(false);
        }
        let again = self.gripped.take().is_some_and(|last| last.elapsed() < Duration::from_millis(shelf::DOUBLE_CLICK_MS));
        if top && again {
            self.expand(event_loop)?;
            return Ok(true);
        }
        if top {
            self.gripped = Some(Instant::now());
        }
        self.dragged = true;
        if let Some(window) = &self.window {
            // The system moves the window. Nothing is drawn again.
            let _ = window.drag_window();
        }
        Ok(true)
    }

    fn apply(&mut self, event_loop: &ActiveEventLoop) -> Result<()> {
        (self.dragged, self.gripped, self.moved) = (false, None, None);
        // A moved panel comes back under its icon, unless it was asked to stay where it was left.
        if self.loose && !self.app.stays_put()? {
            self.loose = false;
            self.app.keep_setting("panel-loose", "no")?;
        }
        // With the panel away, a new message is not read.
        if self.presence == Presence::Tucked {
            self.app.tuck();
        }
        // Away, it is the panel that opens next.
        self.app.in_panel(self.presence != Presence::Window);
        self.app.look(self.presence != Presence::Tucked)?;
        self.zoom = self.app.zoom()?;
        match self.presence {
            Presence::Tucked => {
                self.window = None;
                self.surface = None;
                self.defer_outside = true;
                #[cfg(target_os = "macos")]
                shelf_host::set_dock(false);
                Ok(())
            }
            Presence::Panel => self.open_panel(event_loop),
            Presence::Window => self.open_promoted(event_loop),
        }
    }

    fn open_panel(&mut self, event_loop: &ActiveEventLoop) -> Result<()> {
        // Before the panel is there, because losing the Dock icon also loses the focus.
        #[cfg(target_os = "macos")]
        shelf_host::set_dock(false);
        self.spawn(event_loop, letters(event_loop, PANEL_COLS.into(), PANEL_ROWS.into()), false)?;
        self.set_scale();
        if let Some(window) = self.window.clone() {
            window.set_ime_allowed(true);
            let size = window.inner_size().to_logical::<i32>(point(window.scale_factor()));
            let mut size = (size.width, size.height);
            if self.saved()?.is_none() {
                size = self.first_size();
                let _ = window.request_inner_size(area(size.0, size.1));
            }
            if !self.loose {
                self.dock(event_loop, size);
            }
            window.focus_window();
        }
        self.paint()
    }

    fn paint(&mut self) -> Result<()> {
        paint(&mut self.app, self.window.as_ref(), self.surface.as_mut(), self.scale)
    }

    fn open_promoted(&mut self, event_loop: &ActiveEventLoop) -> Result<()> {
        self.spawn(event_loop, letters(event_loop, 120, 42), true)?;
        self.set_scale();
        if let Some(window) = &self.window {
            window.set_ime_allowed(true);
            window.focus_window();
        }
        #[cfg(target_os = "macos")]
        shelf_host::set_dock(true);
        if let Some(window) = &self.window {
            window.request_redraw();
        }
        Ok(())
    }

    fn spawn(&mut self, event_loop: &ActiveEventLoop, (w, h): (i32, i32), promoted: bool) -> Result<()> {
        self.window = None;
        self.surface = None;
        // The new one has to be told how much is unread.
        self.badge = -1;
        let (least_w, least_h) = if promoted { letters(event_loop, 40, 12) } else { letters(event_loop, 30, 10) };
        let mut attrs = Window::default_attributes()
            .with_title("still")
            .with_window_icon(shelf_host::window_icon())
            .with_inner_size(area(w, h))
            .with_min_inner_size(area(least_w, least_h))
            .with_decorations(promoted)
            .with_visible(true);
        let saved = self.saved()?.map(|place| place.reachable(&shelf_host::screens(event_loop)));
        let at = saved.filter(|_| promoted || self.loose).map(|place| position(place.x, place.y));
        if let Some(place) = saved {
            attrs = attrs.with_inner_size(area(place.w, place.h));
        }
        if let Some(at) = at {
            attrs = attrs.with_position(at);
        }
        #[cfg(target_os = "windows")]
        {
            use winit::platform::windows::WindowAttributesExtWindows;
            attrs = attrs.with_skip_taskbar(!promoted);
        }
        let window = Arc::new(event_loop.create_window(attrs).map_err(|err| anyhow::anyhow!("{}: {err}", word!(tray)))?);
        if let Some(at) = at {
            // Again, because the first one does not count the title bar.
            window.set_outer_position(at);
        }
        let failed = |err| anyhow::anyhow!("{}: {err}", word!(tray));
        let context = softbuffer::Context::new(event_loop.owned_display_handle()).map_err(failed)?;
        let surface = softbuffer::Surface::new(&context, Arc::clone(&window)).map_err(failed)?;
        // Asks the system to leave it out of screenshots and shared screens.
        window.set_content_protected(self.app.unseen());
        self.defer_outside = true;
        self.surface = Some(surface);
        self.window = Some(window);
        self.spawned = Instant::now();
        self.lost = None;
        self.set_level()
    }

    fn dismiss(&mut self, event_loop: &ActiveEventLoop) -> Result<()> {
        self.save_place()?;
        let event = if self.presence == Presence::Window { ShelfEvent::Close } else { ShelfEvent::Escape };
        self.presence = shelf::advance(self.presence, event, 0);
        self.apply(event_loop)
    }

    /// Learns from any press on the icon where it really is.
    fn locate(&mut self, event_loop: &ActiveEventLoop, event: &TrayIconEvent) {
        // Not the release, which can be anywhere.
        let TrayIconEvent::Click { position, rect, button_state: MouseButtonState::Down, .. } = event else { return };
        let Some(icon) = self.tray.as_ref().and_then(|tray| shelf_host::icon_place(tray, event_loop)) else { return };
        // The event is in pixels of the icon's own screen.
        // A Mac's scale is a whole number. The rounded width alone would be a little off.
        let scale = if cfg!(target_os = "macos") { (f64::from(rect.size.width) / f64::from(icon.w.max(1))).round() } else { 1.0 };
        if scale > 0.0 {
            let points = |pixels: f64| (pixels / scale).round() as i32;
            let real = icon.pointed((points(position.x), points(position.y)));
            self.clicked = (real != icon).then_some(real);
        }
    }

    fn in_front(&self) -> bool {
        let away = self.window.as_ref().is_some_and(|window| window.is_minimized() == Some(true));
        // A moved panel that stays on top is in sight without the focus.
        let sight = self.presence == Presence::Panel && self.on_top().unwrap_or(true);
        !away && (sight || shelf::in_front(self.presence, self.lost.map(|lost| lost.elapsed().as_millis() as u64)))
    }

    fn on_click(&mut self, event_loop: &ActiveEventLoop) -> Result<()> {
        // On Windows the press on the icon already took the focus, and that put the panel away.
        if cfg!(target_os = "windows") && self.presence == Presence::Tucked && self.left.take().is_some_and(|left| left.elapsed() < SETTLED) {
            return Ok(());
        }
        let since = self.opened_at.map(|opened| opened.elapsed().as_millis() as u64).unwrap_or(0);
        let previous = self.presence;
        let in_front = self.pressed.take().unwrap_or_else(|| self.in_front());
        let next = shelf::tap(previous, in_front, since);
        if next == previous {
            // What is behind others, or in the Dock, comes back.
            return if next == Presence::Tucked { Ok(()) } else { self.show(event_loop) };
        }
        if next == Presence::Panel {
            self.opened_at = Some(Instant::now());
        }
        self.save_place()?;
        self.presence = next;
        self.apply(event_loop)
    }

    /// Returns true when the process should leave.
    fn on_key(&mut self, event_loop: &ActiveEventLoop, key: Key) -> Result<bool> {
        if self.place_key(event_loop, key)? {
            return Ok(false);
        }
        match shelf::menu_key(key, self.mods) {
            MenuKey::Quit if self.mods.logo => return Ok(self.app.may_quit()),
            MenuKey::Dismiss if matches!(key, Key::Char('w')) && self.mods.logo => {
                self.dismiss(event_loop)?;
                return Ok(false);
            }
            MenuKey::Dismiss if matches!(key, Key::Esc) => {
                if self.app.menu_esc()? {
                    self.dismiss(event_loop)?;
                }
                return Ok(false);
            }
            MenuKey::Quit | MenuKey::Dismiss | MenuKey::Pass => {}
        }
        let leave = self.app.key(key, self.mods)?;
        self.grant(event_loop)?;
        if let Some(window) = &self.window {
            window.set_content_protected(self.app.unseen());
        }
        Ok(leave)
    }
}

impl ApplicationHandler<UserEvent> for MenuHost {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now() + self.app.pace()));
    }

    fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: StartCause) {
        if cause == StartCause::Init && self.tray.is_none() {
            match self.tray() {
                Ok(icon) => {
                    self.tray = Some(icon);
                    #[cfg(target_os = "macos")]
                    shelf_host::wake_run_loop();
                    // Windows hides a new icon, so the panel shows that still is here.
                    #[cfg(target_os = "windows")]
                    if let Err(err) = self.show(event_loop) {
                        return self.stop(event_loop, err);
                    }
                }
                Err(err) => return self.stop(event_loop, err),
            }
        }
        if !matches!(cause, StartCause::ResumeTimeReached { .. }) {
            return;
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now() + self.app.pace()));
        match self.app.tick() {
            Ok(true) => {
                if let Some(window) = &self.window {
                    window.request_redraw();
                }
            }
            Ok(false) => {}
            Err(err) => return self.stop(event_loop, err),
        }
        if let Some(Ok(Some(done))) = self.updating.as_mut().map(Child::try_wait) {
            // A good update ends this copy. If this copy is still here, say what the script said.
            self.updating = None;
            let said = if done.success() { "updated, but this copy stayed open. quit still and open it again" } else { "update failed. nothing changed" };
            self.app.set_status(said.to_string());
            if let Err(err) = self.refresh_menu() {
                return self.stop(event_loop, err);
            }
            if let Some(window) = &self.window {
                window.request_redraw();
            }
        }
        if self.moved.is_some_and(|moved| moved.elapsed() > SETTLED)
            && let Err(err) = self.save_place()
        {
            return self.stop(event_loop, err);
        }
        if self.app.nudged()
            && let Some(window) = &self.window
        {
            window.request_user_attention(Some(UserAttentionType::Informational));
        }
        if self.badge != self.app.badge() {
            self.badge = self.app.badge();
            shelf_host::count(self.badge, self.tray.as_ref(), self.window.as_deref());
        }
        self.follow(event_loop);
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        if let UserEvent::Tray(event) = &event {
            self.locate(event_loop, event);
        }
        let result = match event {
            UserEvent::Menu(event) => {
                let done = self.choose(event_loop, event.id.0.as_str());
                // macOS flips a check mark by itself, so set them all again.
                done.and_then(|()| self.refresh_menu())
            }
            #[cfg(target_os = "windows")]
            UserEvent::Again => self.show(event_loop),
            // The pointer is on the icon, so the menu may open next.
            UserEvent::Tray(TrayIconEvent::Enter { .. }) => self.refresh_menu(),
            UserEvent::Tray(TrayIconEvent::Click { button: TrayButton::Left, button_state: MouseButtonState::Down, .. }) => {
                self.pressed = Some(self.in_front());
                Ok(())
            }
            UserEvent::Tray(TrayIconEvent::Click {
                button: TrayButton::Left,
                button_state: MouseButtonState::Up,
                ..
            })
            | UserEvent::Tray(TrayIconEvent::DoubleClick {
                button: TrayButton::Left,
                ..
            }) => self.on_click(event_loop),
            UserEvent::Tray(_) => Ok(()),
        };
        if let Err(err) = result {
            self.stop(event_loop, err);
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        // The panel's last events can come after the window that replaced it.
        if self.window.as_ref().is_none_or(|window| window.id() != id) {
            return;
        }
        let paint_again = !matches!(event, WindowEvent::RedrawRequested);
        if let WindowEvent::Focused(focused) = event {
            self.lost = (!focused).then(Instant::now);
        }
        let result = match event {
            WindowEvent::CloseRequested => self.dismiss(event_loop).map(|()| false),
            WindowEvent::RedrawRequested => {
                self.paint().map(|()| false)
            }
            WindowEvent::Focused(true) => {
                self.defer_outside = false;
                self.app.look(true).map(|()| false)
            }
            WindowEvent::Moved(_) => {
                if self.dragged || (self.presence == Presence::Window && self.spawned.elapsed() > SETTLED) {
                    if self.presence == Presence::Panel && !self.loose {
                        self.loose = true;
                        if let Err(err) = self.set_level() {
                            self.stop(event_loop, err);
                        }
                    }
                    self.gripped = None;
                    self.moved = Some(Instant::now());
                }
                return;
            }
            WindowEvent::Resized(_) => {
                if self.spawned.elapsed() > SETTLED {
                    self.moved = Some(Instant::now());
                }
                Ok(false)
            }
            // A new panel that loses the focus lost it to macOS, not to a click outside.
            WindowEvent::Focused(false) if self.presence == Presence::Panel && self.spawned.elapsed() < SETTLED => {
                if let Some(window) = &self.window {
                    window.focus_window();
                }
                Ok(false)
            }
            WindowEvent::Focused(false) if !self.defer_outside && self.presence == Presence::Panel && !self.loose => {
                if let Err(err) = self.save_place() {
                    return self.stop(event_loop, err);
                }
                self.presence = shelf::advance(self.presence, ShelfEvent::Outside, 0);
                self.left = Some(Instant::now());
                self.apply(event_loop).map(|()| false)
            }
            WindowEvent::Focused(false) if !self.defer_outside => {
                self.app.hover(None);
                self.app.look(false).map(|()| false)
            }
            WindowEvent::ModifiersChanged(mods) => {
                self.mods = held(mods.state());
                Ok(false)
            }
            WindowEvent::CursorMoved { position: PhysicalPosition { x, y }, .. } => {
                let cell = |at: f64, size: u32| (at.max(0.0) / f64::from(size * self.scale)) as u16;
                self.cursor = (cell(x, CELL_W), cell(y, CELL_H));
                if cfg!(target_os = "windows") {
                    let was = self.edge();
                    self.pointer = PhysicalPosition::new(x, y);
                    let edge = self.edge();
                    if let Some(window) = self.window.as_ref().filter(|_| was != edge) {
                        window.set_cursor(edge.map_or(CursorIcon::Default, CursorIcon::from));
                    }
                }
                if !(self.app.hover(Some(self.cursor)) | self.app.drag(self.cursor.0, self.cursor.1)) {
                    return;
                }
                Ok(false)
            }
            WindowEvent::CursorLeft { .. } => {
                self.app.hover(None);
                Ok(false)
            }
            WindowEvent::ScaleFactorChanged { .. } => {
                self.set_scale();
                Ok(false)
            }
            WindowEvent::Ime(Ime::Commit(text)) => {
                self.app.paste(&text);
                Ok(false)
            }
            WindowEvent::DroppedFile(path) => {
                self.app.drop_file(&path);
                Ok(false)
            }
            WindowEvent::KeyboardInput { event, .. } if event.state == ElementState::Pressed => {
                if event.repeat && event.logical_key == WinitKey::Named(NamedKey::Enter) {
                    return;
                }
                let Some(key) = named_winit(&event.logical_key) else { return };
                match self.on_key(event_loop, key) {
                    Ok(true) => {
                        event_loop.exit();
                        return;
                    }
                    Ok(false) => Ok(false),
                    Err(err) => Err(err),
                }
            }
            WindowEvent::MouseInput { state: ElementState::Released, button: MouseButton::Left, .. } => return self.app.release(),
            WindowEvent::MouseInput { state: ElementState::Pressed, button: MouseButton::Left, .. } => {
                // An earlier press that moved nothing is not a drag.
                self.dragged = false;
                let clicked = match self.grab(event_loop) {
                    Ok(false) => self.app.click_with(self.cursor.0, self.cursor.1, self.mods.shift),
                    grabbed => grabbed.map(drop),
                };
                let clicked = clicked.and_then(|()| if self.app.wants_resize() { self.expand(event_loop) } else { self.grant(event_loop) });
                if let Some(window) = &self.window {
                    window.set_content_protected(self.app.unseen());
                }
                clicked.map(|()| false)
            }
            WindowEvent::MouseWheel { delta, .. } => {
                self.wheel += match delta {
                    MouseScrollDelta::LineDelta(_, lines) => f64::from(lines),
                    MouseScrollDelta::PixelDelta(by) => by.y / f64::from(2 * CELL_H * self.scale),
                };
                let mut result = Ok(false);
                while self.wheel.abs() >= 1.0 {
                    if let Err(err) = self.app.wheel(self.wheel > 0.0, self.cursor.0, self.cursor.1) {
                        result = Err(err);
                        break;
                    }
                    self.wheel -= self.wheel.signum();
                }
                result
            }
            _ => Ok(false),
        };
        if let Err(err) = result {
            self.stop(event_loop, err);
            return;
        }
        if paint_again
            && let Some(window) = &self.window
        {
            window.request_redraw();
        }
    }
}
