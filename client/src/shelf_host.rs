//! macOS menu bar and Windows notification-area host for the pixel thread.
//!
//! The process starts without a Dock or taskbar button. A click shows the
//! 320 by 420 panel under the icon. A second click within the double-click
//! interval replaces it with a normal window.

use crate::input::{self, Action, Focus};
use crate::parse::Item;
use crate::place::Place;
use crate::shelf::{self, Presence, ShelfEvent};
use crate::window;
use anyhow::{Context, Result};
use std::num::NonZeroU32;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, NamedKey};
use winit::window::{Window, WindowId, WindowLevel};
use winit::dpi::{PhysicalPosition, PhysicalSize};

struct Frame {
    window: Arc<Window>,
    surface: softbuffer::Surface<winit::event_loop::OwnedDisplayHandle, Arc<Window>>,
    scale: u32,
}

struct Host {
    items: Vec<Item>,
    frames: Vec<image::RgbImage>,
    stills: crate::thumbs::Stills,
    feed: crate::thumbs::Feed,
    presence: Presence,
    opened_at: Option<Instant>,
    tick: u32,
    tray: Option<TrayIcon>,
    quit_id: Option<tray_icon::menu::MenuId>,
    anchor: Option<tray_icon::Rect>,
    frame: Option<Frame>,
    defer_outside: bool,
    focus: Focus,
    body_origin: Option<u32>,
    ctrl: bool,
    alt: bool,
    logo: bool,
    cursor: Option<PhysicalPosition<f64>>,
    wheel_px: f64,
    dragging: Option<f64>,
}

enum UserEvent {
    Tray(TrayIconEvent),
    Menu(MenuEvent),
}

pub fn run(items: Vec<Item>, frames: Vec<image::RgbImage>, stills: crate::thumbs::Stills, feed: crate::thumbs::Feed) -> Result<()> {
    let mut builder = EventLoop::<UserEvent>::with_user_event();
    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
        builder.with_activation_policy(ActivationPolicy::Accessory);
    }
    let event_loop = builder.build().map_err(|err| anyhow::anyhow!("shelf: {err}"))?;
    let proxy = event_loop.create_proxy();
    TrayIconEvent::set_event_handler(Some(move |event| {
        let _ = proxy.send_event(UserEvent::Tray(event));
    }));
    let proxy = event_loop.create_proxy();
    MenuEvent::set_event_handler(Some(Arc::new(move |event| {
        let _ = proxy.send_event(UserEvent::Menu(event));
    })));
    let mut host = Host {
        items,
        frames,
        stills,
        feed,
        presence: Presence::Tucked,
        opened_at: None,
        tick: 0,
        tray: None,
        quit_id: None,
        anchor: None,
        frame: None,
        defer_outside: true,
        focus: Focus { scroll: 0, selected: None },
        body_origin: None,
        ctrl: false,
        alt: false,
        logo: false,
        cursor: None,
        wheel_px: 0.0,
        dragging: None,
    };
    event_loop.run_app(&mut host).map_err(|err| anyhow::anyhow!("shelf: {err}"))
}

impl Host {
    fn painted(&self) -> window::Paint {
        window::paint_media(&self.items, self.tick, &self.frames, &self.stills)
    }

    fn bitmap(&self, promoted: bool) -> image::RgbImage {
        let paint = self.painted();
        let mut image = if promoted {
            paint.image.clone()
        } else {
            let origin = self.origin_of(&paint.image);
            window::panel_at(&paint.image, origin).image
        };
        if let Some(index) = self.focus.selected {
            if let Some(view_y) = self.view_y(&paint, index, promoted, image.height()) {
                window::mark_row(&mut image, view_y);
            }
        }
        image
    }

    fn origin_of(&self, full: &image::RgbImage) -> u32 {
        match window::body_limits(full) {
            Some((min, max)) => self.body_origin.unwrap_or(max).clamp(min, max),
            None => 0,
        }
    }

    fn view_y(&self, paint: &window::Paint, index: u16, promoted: bool, view_h: u32) -> Option<u32> {
        let band = paint.bands.get(usize::from(index))?;
        let y = if promoted {
            band.y
        } else if let Some((min, max)) = window::body_limits(&paint.image) {
            let origin = self.body_origin.unwrap_or(max).clamp(min, max);
            if band.y < origin || band.y >= origin + (window::PANEL_H - window::HEADER - window::COMPOSER) {
                return None;
            }
            window::HEADER + band.y - origin
        } else {
            band.y
        };
        if y + window::ROW_H <= view_h.saturating_sub(window::COMPOSER) { Some(y) } else { None }
    }

    fn reveal(&mut self, paint: &window::Paint) {
        let Some(index) = self.focus.selected else { return };
        let Some(band) = paint.bands.get(usize::from(index)) else { return };
        let Some((min, max)) = window::body_limits(&paint.image) else { return };
        let body_h = window::PANEL_H - window::HEADER - window::COMPOSER;
        let mut origin = self.body_origin.unwrap_or(max).clamp(min, max);
        if band.y < origin {
            origin = band.y;
        } else if band.y.saturating_add(band.h) > origin.saturating_add(body_h) {
            origin = band.y.saturating_add(band.h).saturating_sub(body_h);
        }
        self.body_origin = Some(origin.clamp(min, max));
    }

    fn arm_newest(&mut self) {
        let paint = self.painted();
        let rows = u16::try_from(paint.bands.len()).unwrap_or(u16::MAX);
        if rows == 0 {
            return;
        }
        self.focus.selected = Some(rows - 1);
        self.body_origin = window::body_limits(&paint.image).map(|(_, max)| max);
    }

    fn act(&mut self, event_loop: &ActiveEventLoop, action: Action) -> Result<()> {
        let paint = self.painted();
        let rows = u16::try_from(paint.bands.len()).unwrap_or(u16::MAX);
        let page = ((window::PANEL_H - window::HEADER - window::COMPOSER) / window::ROW_H).max(1) as u16;
        match action {
            Action::Quit => {
                event_loop.exit();
                return Ok(());
            }
            Action::Dismiss => {
                let shelf_event = if self.presence == Presence::Window { ShelfEvent::Close } else { ShelfEvent::Escape };
                self.presence = shelf::advance(self.presence, shelf_event, 0);
                return self.apply(event_loop);
            }
            Action::Move(motion) => {
                self.focus = input::focus_move(self.focus, rows, page, motion);
                if self.presence == Presence::Panel {
                    self.reveal(&paint);
                }
            }
            Action::Select(index) => {
                self.focus = input::focus_click(self.focus, index, rows);
                if self.presence == Presence::Panel {
                    self.reveal(&paint);
                }
            }
            Action::Room(_) => {}
        }
        if let Some(frame) = &self.frame {
            frame.window.request_redraw();
        }
        Ok(())
    }

    fn pointer_band(&self, paint: &window::Paint, promoted: bool) -> Option<u16> {
        let (cursor, scale) = (self.cursor?, self.frame.as_ref()?.scale.max(1));
        let local = (cursor.y / f64::from(scale)).floor().max(0.0) as u32;
        let view_h = if promoted { paint.image.height() } else { window::panel_at(&paint.image, self.origin_of(&paint.image)).image.height() };
        if local < window::HEADER || local + window::COMPOSER >= view_h {
            return None;
        }
        let source = if promoted {
            local
        } else {
            self.origin_of(&paint.image) + local - window::HEADER
        };
        window::band_at(&paint.bands, source).and_then(|index| u16::try_from(index).ok())
    }

    fn make_tray(&mut self) -> Result<TrayIcon> {
        let menu = Menu::new();
        let quit = MenuItem::new("Quit still", true, None);
        self.quit_id = Some(quit.id().clone());
        menu.append(&quit).map_err(|err| anyhow::anyhow!("shelf menu: {err}"))?;
        let mut builder = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("still")
            .with_menu_on_left_click(false)
            .with_title("still");
        #[cfg(target_os = "macos")]
        {
            builder = builder.with_icon_templated(mark_icon(true)?);
        }
        #[cfg(not(target_os = "macos"))]
        {
            builder = builder.with_icon(mark_icon(false)?);
        }
        builder.build().map_err(|err| anyhow::anyhow!("shelf icon: {err}"))
    }

    fn show(&mut self, event_loop: &ActiveEventLoop, promoted: bool) -> Result<()> {
        self.stills.extend(self.feed.drain());
        let image = self.bitmap(promoted);
        let (factor, monitor_w, monitor_h) = display_metrics(event_loop);
        let scale = window::present_scale(image.width(), image.height(), factor, monitor_w, monitor_h);
        let (width, height, _) = window::scale_pack(&image, scale);
        self.frame = None;
        let mut attrs = Window::default_attributes()
            .with_title("still")
            .with_inner_size(PhysicalSize::new(width, height))
            .with_decorations(promoted)
            .with_resizable(false)
            .with_visible(true);
        if !promoted {
            attrs = attrs.with_window_level(WindowLevel::AlwaysOnTop);
        }
        #[cfg(target_os = "windows")]
        {
            use winit::platform::windows::WindowAttributesExtWindows;
            attrs = attrs.with_skip_taskbar(!promoted);
        }
        let window = Arc::new(
            event_loop
                .create_window(attrs)
                .map_err(|err| anyhow::anyhow!("shelf window: {err}"))?,
        );
        if let Some(rect) = self.anchor {
            let (x, y) = place_under_icon(rect, width, height, monitor_w);
            window.set_outer_position(PhysicalPosition::new(x, y));
        }
        #[cfg(target_os = "macos")]
        set_dock(promoted);
        let context = softbuffer::Context::new(event_loop.owned_display_handle())
            .map_err(|err| anyhow::anyhow!("shelf surface: {err}"))?;
        let mut surface = softbuffer::Surface::new(&context, Arc::clone(&window))
            .map_err(|err| anyhow::anyhow!("shelf surface: {err}"))?;
        surface
            .resize(NonZeroU32::new(width).context("width")?, NonZeroU32::new(height).context("height")?)
            .map_err(|err| anyhow::anyhow!("shelf surface: {err}"))?;
        self.defer_outside = true;
        self.frame = Some(Frame { window, surface, scale });
        self.present(&image)
    }

    fn present(&mut self, image: &image::RgbImage) -> Result<()> {
        let Some(frame) = self.frame.as_mut() else {
            return Ok(());
        };
        let (_, _, pixels) = window::scale_pack(image, frame.scale);
        let mut buffer = frame.surface.buffer_mut().map_err(|err| anyhow::anyhow!("shelf surface: {err}"))?;
        if buffer.len() != pixels.len() {
            anyhow::bail!("shelf surface is {} pixels and the frame is {}", buffer.len(), pixels.len());
        }
        buffer.copy_from_slice(&pixels);
        buffer.present().map_err(|err| anyhow::anyhow!("shelf surface: {err}"))?;
        Ok(())
    }

    fn apply(&mut self, event_loop: &ActiveEventLoop) -> Result<()> {
        match self.presence {
            Presence::Tucked => {
                self.frame = None;
                self.defer_outside = true;
                Ok(())
            }
            Presence::Panel => self.show(event_loop, false),
            Presence::Window => self.show(event_loop, true),
        }
    }

    fn on_click(&mut self, event_loop: &ActiveEventLoop, rect: tray_icon::Rect) -> Result<()> {
        self.anchor = Some(rect);
        let since = self.opened_at.map(|opened| opened.elapsed().as_millis() as u64).unwrap_or(0);
        let previous = self.presence;
        let next = shelf::advance(previous, ShelfEvent::Click, since);
        if next == previous {
            return Ok(());
        }
        if next == Presence::Panel {
            self.opened_at = Some(Instant::now());
        }
        if previous == Presence::Tucked && next == Presence::Panel {
            self.focus = Focus { scroll: 0, selected: None };
            self.body_origin = None;
            self.arm_newest();
        }
        self.presence = next;
        self.apply(event_loop)
    }
}

impl ApplicationHandler<UserEvent> for Host {
    fn resumed(&mut self, _event_loop: &ActiveEventLoop) {}

    fn new_events(&mut self, event_loop: &ActiveEventLoop, cause: StartCause) {
        if cause != StartCause::Init || self.tray.is_some() {
            return;
        }
        match self.make_tray() {
            Ok(icon) => {
                self.tray = Some(icon);
                #[cfg(target_os = "macos")]
                wake_run_loop();
            }
            Err(err) => {
                eprintln!("still: {err:#}");
                event_loop.exit();
            }
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        let result = match event {
            UserEvent::Menu(event) => {
                if self.quit_id.as_ref() == Some(&event.id) {
                    event_loop.exit();
                }
                Ok(())
            }
            UserEvent::Tray(TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                rect,
                ..
            })
            | UserEvent::Tray(TrayIconEvent::DoubleClick {
                button: MouseButton::Left,
                rect,
                ..
            }) => self.on_click(event_loop, rect),
            UserEvent::Tray(_) => Ok(()),
        };
        if let Err(err) = result {
            eprintln!("still: {err:#}");
            event_loop.exit();
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        let result = match event {
            WindowEvent::CloseRequested => {
                let shelf_event = if self.presence == Presence::Window {
                    ShelfEvent::Close
                } else {
                    ShelfEvent::Escape
                };
                self.presence = shelf::advance(self.presence, shelf_event, 0);
                self.apply(event_loop)
            }
            WindowEvent::Focused(true) => {
                self.defer_outside = false;
                Ok(())
            }
            WindowEvent::Focused(false) if !self.defer_outside && self.presence == Presence::Panel => {
                self.presence = shelf::advance(self.presence, ShelfEvent::Outside, 0);
                self.apply(event_loop)
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                let state = modifiers.state();
                self.ctrl = state.control_key();
                self.alt = state.alt_key();
                self.logo = state.super_key();
                Ok(())
            }
            WindowEvent::CursorMoved { position, .. } => {
                let previous = self.dragging;
                self.cursor = Some(position);
                if let Some(last) = previous {
                    let scale = self.frame.as_ref().map(|frame| frame.scale).unwrap_or(1).max(1);
                    let steps = ((position.y - last) / f64::from(scale) / f64::from(window::ROW_H)).trunc() as i32;
                    if let Some(action) = input::on_drag(steps) {
                        self.dragging = Some(last + f64::from(steps) * f64::from(window::ROW_H) * f64::from(scale));
                        self.act(event_loop, action)
                    } else {
                        Ok(())
                    }
                } else {
                    Ok(())
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let steps = match delta {
                    winit::event::MouseScrollDelta::LineDelta(_, y) => y.round() as i32,
                    winit::event::MouseScrollDelta::PixelDelta(pos) => {
                        self.wheel_px += pos.y;
                        let steps = (self.wheel_px / 48.0).trunc() as i32;
                        self.wheel_px -= f64::from(steps) * 48.0;
                        steps
                    }
                };
                if steps == 0 {
                    Ok(())
                } else {
                    self.act(event_loop, Action::Move(input::Motion::Lines(-steps)))
                }
            }
            WindowEvent::MouseInput { state, button, .. }
                if state == ElementState::Released && button == winit::event::MouseButton::Left =>
            {
                self.dragging = None;
                Ok(())
            }
            WindowEvent::MouseInput { state, button, .. }
                if state == ElementState::Pressed && button == winit::event::MouseButton::Left =>
            {
                self.dragging = self.cursor.map(|cursor| cursor.y);
                let index = {
                    let paint = self.painted();
                    let promoted = self.presence == Presence::Window;
                    self.pointer_band(&paint, promoted)
                };
                if let Some(action) = input::on_click(index) {
                    self.act(event_loop, action)
                } else {
                    Ok(())
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state != ElementState::Pressed || event.repeat {
                    Ok(())
                } else if let Some(named) = named_winit(&event.logical_key) {
                    if let Some(action) = input::on_key(named, input::Mods { ctrl: self.ctrl, alt: self.alt, logo: self.logo, shift: false }) {
                        self.act(event_loop, action)
                    } else {
                        Ok(())
                    }
                } else {
                    Ok(())
                }
            }
            WindowEvent::RedrawRequested => {
                self.stills.extend(self.feed.drain());
                let image = self.bitmap(self.presence == Presence::Window);
                self.present(&image)
            }
            _ => Ok(()),
        };
        if let Err(err) = result {
            eprintln!("still: {err:#}");
            event_loop.exit();
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.frame.is_some() {
            self.tick = self.tick.wrapping_add(1);
            if let Some(frame) = &self.frame {
                frame.window.request_redraw();
            }
            event_loop.set_control_flow(ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(250)));
        } else {
            event_loop.set_control_flow(ControlFlow::Wait);
        }
    }
}

pub(crate) fn display_metrics(event_loop: &ActiveEventLoop) -> (f64, u32, u32) {
    let monitor = event_loop.primary_monitor().or_else(|| event_loop.available_monitors().next());
    match monitor {
        Some(monitor) => {
            let size = monitor.size();
            (monitor.scale_factor(), size.width, size.height)
        }
        None => (2.0, 2560, 1600),
    }
}

/// Each screen without its menu bar and Dock, the main one first.
#[cfg(target_os = "macos")]
pub(crate) fn screens(_: &ActiveEventLoop) -> Vec<Place> {
    let Some(marker) = objc2::MainThreadMarker::new() else { return Vec::new() };
    let screens = objc2_app_kit::NSScreen::screens(marker);
    // macOS counts up from the bottom of the main screen.
    let Some(top) = screens.iter().next().map(|main| main.frame().size.height) else { return Vec::new() };
    let place = |screen: objc2::rc::Retained<objc2_app_kit::NSScreen>| {
        let free = screen.visibleFrame();
        Place {
            x: free.origin.x.round() as i32,
            y: (top - free.origin.y - free.size.height).round() as i32,
            w: free.size.width as i32,
            h: free.size.height as i32,
        }
    };
    screens.iter().map(place).collect()
}

/// Each screen without its taskbar, in pixels, the main one first.
#[cfg(not(target_os = "macos"))]
pub(crate) fn screens(event_loop: &ActiveEventLoop) -> Vec<Place> {
    use winit::platform::windows::MonitorHandleExtWindows;
    let main = event_loop.primary_monitor();
    let mut all: Vec<_> = event_loop.available_monitors().collect();
    all.sort_by_key(|monitor| Some(monitor) != main.as_ref());
    let place = |monitor: winit::monitor::MonitorHandle| {
        let (at, size) = (monitor.position(), monitor.size());
        crate::os::free_screen(monitor.hmonitor()).unwrap_or(Place { x: at.x, y: at.y, w: size.width as i32, h: size.height as i32 })
    };
    all.into_iter().map(place).collect()
}

/// Where the icon is in the menu bar now, in points.
#[cfg(target_os = "macos")]
pub(crate) fn icon_place(tray: &tray_icon::TrayIcon, _: &ActiveEventLoop) -> Option<Place> {
    let marker = objc2::MainThreadMarker::new()?;
    let frame = tray.ns_status_item()?.button(marker)?.window()?.frame();
    let top = objc2_app_kit::NSScreen::screens(marker).iter().next()?.frame().size.height;
    Some(Place {
        x: frame.origin.x.round() as i32,
        y: (top - frame.origin.y - frame.size.height).round() as i32,
        w: frame.size.width.round() as i32,
        h: frame.size.height.round() as i32,
    })
}

/// Where the icon is in the tray, in pixels.
#[cfg(not(target_os = "macos"))]
pub(crate) fn icon_place(tray: &tray_icon::TrayIcon, _: &ActiveEventLoop) -> Option<Place> {
    let rect = tray.rect()?;
    Some(Place { x: rect.position.x.round() as i32, y: rect.position.y.round() as i32, w: rect.size.width as i32, h: rect.size.height as i32 })
}

pub(crate) fn place_under_icon(rect: tray_icon::Rect, width: u32, height: u32, monitor_w: u32) -> (i32, i32) {
    let icon_right = rect.position.x.round() as i32 + rect.size.width as i32;
    let limit = (monitor_w as i32 - width as i32).max(0);
    let x = (icon_right - width as i32).clamp(0, limit);
    let y = if cfg!(target_os = "windows") {
        rect.position.y.round() as i32 - height as i32
    } else {
        rect.position.y.round() as i32 + rect.size.height as i32
    };
    (x, y.max(0))
}

pub(crate) fn named_winit(key: &Key) -> Option<input::Key> {
    Some(match key {
        Key::Named(NamedKey::ArrowDown) => input::Key::Down,
        Key::Named(NamedKey::ArrowUp) => input::Key::Up,
        Key::Named(NamedKey::PageDown) => input::Key::PageDown,
        Key::Named(NamedKey::PageUp) => input::Key::PageUp,
        Key::Named(NamedKey::Home) => input::Key::Home,
        Key::Named(NamedKey::End) => input::Key::End,
        Key::Named(NamedKey::Enter) => input::Key::Enter,
        Key::Named(NamedKey::Escape) => input::Key::Esc,
        Key::Named(NamedKey::Tab) => input::Key::Tab,
        Key::Named(NamedKey::ArrowLeft) => input::Key::Left,
        Key::Named(NamedKey::ArrowRight) => input::Key::Right,
        Key::Named(NamedKey::Backspace) => input::Key::Backspace,
        Key::Named(NamedKey::Delete) => input::Key::Delete,
        Key::Named(NamedKey::Space) => input::Key::Space,
        Key::Character(text) => input::Key::Char(text.chars().next()?),
        _ => return None,
    })
}

/// The icon in a window's title bar and on its taskbar button. A Mac shows neither.
pub(crate) fn window_icon() -> Option<winit::window::Icon> {
    if cfg!(target_os = "macos") {
        return None;
    }
    let icon = crate::brand::app_icon_at(64);
    winit::window::Icon::from_rgba(icon.clone().into_raw(), icon.width(), icon.height()).ok()
}

/// Shows how much is unread, next to the icon and on the Dock.
#[cfg(target_os = "macos")]
pub(crate) fn count(unread: i64, tray: Option<&TrayIcon>, _: Option<&Window>) {
    set_badge(unread);
    // There is no Dock icon while the panel is away, so the count is here too.
    if let Some(tray) = tray {
        tray.set_title(Some(if unread > 0 { unread.to_string() } else { String::new() }));
    }
}

/// Shows how much is unread: a dot on the icon and words when it is pointed at, and a number on the taskbar button.
#[cfg(not(target_os = "macos"))]
pub(crate) fn count(unread: i64, tray: Option<&TrayIcon>, window: Option<&Window>) {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let words = if unread > 0 { format!("still: {unread} unread") } else { "still".to_string() };
    if let Some(tray) = tray {
        let _ = tray.set_tooltip(Some(&words));
        let _ = mark_icon(false).map(|icon| if unread > 0 { dotted_icon().unwrap_or(icon) } else { icon }).map(|icon| tray.set_icon(Some(icon)));
    }
    if let Some(RawWindowHandle::Win32(handle)) = window.and_then(|window| window.window_handle().ok()).map(|handle| handle.as_raw()) {
        crate::os::count_on_taskbar(handle.hwnd.get(), unread, &words);
    }
}

pub(crate) fn mark_icon(template: bool) -> Result<Icon> {
    mark(template, false)
}

/// The mark with a dot in its corner, for something unread.
#[cfg(not(target_os = "macos"))]
fn dotted_icon() -> Result<Icon> {
    mark(false, true)
}

fn mark(template: bool, dot: bool) -> Result<Icon> {
    // The 14-pixel mark, doubled, with room around it.
    let side = 36u32;
    let mut rgba = vec![0u8; (side * side * 4) as usize];
    crate::brand::pixels(&crate::brand::MARK, |x, y, _| {
        for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            let index = (((4 + y * 2 + dy) * side + 4 + x * 2 + dx) * 4) as usize;
            rgba[index..index + 4].copy_from_slice(if template { &[0, 0, 0, 255] } else { &[240, 196, 72, 255] });
        }
    });
    if dot {
        for (x, y) in (0..14).flat_map(|x| (0..14).map(move |y| (x, y))) {
            // A gap around it, so it is a dot on the mark and not a part of it.
            let color = if (2..12).contains(&x) && (2..12).contains(&y) { [255, 96, 80, 255] } else { [0; 4] };
            let index = (((side - 14 + y) * side + side - 14 + x) * 4) as usize;
            rgba[index..index + 4].copy_from_slice(&color);
        }
    }
    Icon::from_rgba(rgba, side, side).map_err(|err| anyhow::anyhow!("shelf icon: {err}"))
}

/// Puts the full-square mark on the Dock. A bare binary otherwise shows its window inside a tile.
#[cfg(target_os = "macos")]
pub(crate) fn install_icon() {
    use objc2::AnyThread;
    use objc2_app_kit::{NSApplication, NSImage};
    use objc2_foundation::NSData;
    // Still.app has its own icon. This one costs 32 MB there, for nothing.
    if std::env::current_exe().is_ok_and(|exe| exe.parent().is_some_and(|dir| dir.ends_with("Contents/MacOS"))) {
        return;
    }
    let Some(marker) = objc2::MainThreadMarker::new() else {
        return;
    };
    let mut png = Vec::new();
    if crate::brand::app_icon_at(256).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).is_err() {
        return;
    }
    // dataWithBytes copies, so the buffer only has to live through this call.
    let data = unsafe { NSData::dataWithBytes_length(png.as_ptr().cast(), png.len()) };
    let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) else {
        return;
    };
    let app = NSApplication::sharedApplication(marker);
    unsafe { app.setApplicationIconImage(Some(&image)) };
}

/// The number of unread messages on the Dock icon, or none.
#[cfg(target_os = "macos")]
fn set_badge(unread: i64) {
    let Some(marker) = objc2::MainThreadMarker::new() else {
        return;
    };
    let label = (unread > 0).then(|| objc2_foundation::NSString::from_str(&unread.to_string()));
    objc2_app_kit::NSApplication::sharedApplication(marker).dockTile().setBadgeLabel(label.as_deref());
}

#[cfg(target_os = "macos")]
pub(crate) fn set_dock(regular: bool) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
    let Some(marker) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(marker);
    let policy = if regular {
        NSApplicationActivationPolicy::Regular
    } else {
        NSApplicationActivationPolicy::Accessory
    };
    let _ = app.setActivationPolicy(policy);
}

#[cfg(target_os = "macos")]
pub(crate) fn wake_run_loop() {
    use objc2_core_foundation::CFRunLoop;
    let run_loop = CFRunLoop::main().unwrap();
    CFRunLoop::wake_up(&run_loop);
}
