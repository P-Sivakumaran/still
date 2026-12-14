//! Work that needs a Mac framework and is kept out of the app that holds your messages: a map
//! picture, a page of a PDF, and the window for signing in. still starts itself again with
//! `--helper`, so the terminal, the window, and the panel all get the same.

use crate::whatsapp::Net;
use anyhow::{bail, Context, Result};
use image::{Rgb, RgbImage};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

const SANDBOX: &str = include_str!("reel.sb");
/// A map in points. The picture has the screen's own pixels, so up to twice this.
const MAP: (u32, u32) = (1200, 800);
/// The largest page picture.
const PAGE: (u32, u32) = (1600, 2000);
const MOST_PAGE: u64 = PAGE.0 as u64 * PAGE.1 as u64 * 3 + 64;
const MOST_MAP: u64 = 32 * 1024 * 1024;

/// Where something is, in millionths of a degree: latitude, then longitude.
pub type Spot = (i32, i32);

/// A place on Earth, or none. It comes from a stranger.
pub fn spot(lat: f64, lon: f64) -> Option<Spot> {
    // Nothing is at 0, 0. It means the place was left out.
    let real = lat.abs() <= 85.0 && lon.abs() <= 180.0 && (lat, lon) != (0.0, 0.0);
    real.then(|| ((lat * 1e6).round() as i32, (lon * 1e6).round() as i32))
}

/// Which part of the world a map shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    lat: f64,
    lon: f64,
    /// Degrees of latitude from top to bottom.
    span: f64,
}

impl View {
    /// All of `spots`, with room around them. One place gets its neighborhood.
    pub fn around(spots: &[Spot]) -> Option<Self> {
        let span = |pick: fn(&Spot) -> i32| {
            let all = || spots.iter().map(pick);
            Some((f64::from(all().min()?) / 1e6, f64::from(all().max()?) / 1e6))
        };
        let ((south, north), (west, east)) = (span(|spot| spot.0)?, span(|spot| spot.1)?);
        let view = Self { lat: (south + north) / 2.0, lon: (west + east) / 2.0, span: 0.012 };
        let wide = (east - west) / view.stretch();
        Some(Self { span: ((north - south).max(wide) * 1.4).clamp(0.012, 120.0), ..view })
    }

    /// Degrees of longitude across, for each degree of latitude down.
    fn stretch(self) -> f64 {
        f64::from(MAP.0) / f64::from(MAP.1) / self.lat.to_radians().cos().max(0.05)
    }

    pub fn zoom(self, closer: bool) -> Self {
        Self { span: (if closer { self.span / 2.0 } else { self.span * 2.0 }).clamp(0.0015, 120.0), ..self }
    }

    /// Moves by a third of the picture.
    pub fn pan(self, east: i32, north: i32) -> Self {
        let lat = (self.lat + f64::from(north) * self.span / 3.0).clamp(-80.0, 80.0);
        let lon = self.lon + f64::from(east) * self.span * self.stretch() / 3.0;
        Self { lat, lon: (lon + 540.0).rem_euclid(360.0) - 180.0, ..self }
    }
}

/// Opens a place in the Maps app. The address is made of two numbers and nothing a stranger wrote.
pub fn open_maps((lat, lon): Spot) -> Result<()> {
    let at = format!("{:.6},{:.6}", f64::from(lat) / 1e6, f64::from(lon) / 1e6);
    if !Command::new("/usr/bin/open").arg(format!("maps://?ll={at}&q={at}")).status()?.success() {
        bail!("Maps did not open");
    }
    Ok(())
}

/// One process, gone when this is dropped.
struct Stop(Child);

impl Drop for Stop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn me() -> Result<PathBuf> {
    if !cfg!(target_os = "macos") {
        bail!("this needs macOS");
    }
    Ok(std::env::current_exe()?.canonicalize()?)
}

/// A map from Apple, with a pin at each place. Apple learns which part of the world was looked at.
pub fn map(view: View, spots: &[Spot], pin: [u8; 3], edge: [u8; 3]) -> Result<RgbImage> {
    map_by(&me()?, view, spots, pin, edge)
}

pub fn map_by(exe: &Path, view: View, spots: &[Spot], pin: [u8; 3], edge: [u8; 3]) -> Result<RgbImage> {
    let child = Command::new(exe).args(["--helper", "map"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    let mut child = Stop(child);
    // On its input, because any program can read another's arguments.
    let ask = json!({"lat": view.lat, "lon": view.lon, "span": view.span, "wide": view.span * view.stretch(), "spots": spots});
    let mut input = child.0.stdin.take().context("helper input")?;
    writeln!(input, "{ask}")?;
    let mut output = BufReader::new(child.0.stdout.take().context("helper output")?.take(MOST_MAP));
    let mut line = String::new();
    output.read_line(&mut line)?;
    let pins: Vec<(f64, f64)> = serde_json::from_str::<Value>(&line)
        .ok()
        .and_then(|pins| pins.as_array().map(|all| all.iter().filter_map(|at| Some((at[0].as_f64()?, at[1].as_f64()?))).collect()))
        .context("No map came. Check the network, then try again")?;
    let mut png = Vec::new();
    output.read_to_end(&mut png)?;
    let mut image = crate::preview::decode_photo(&png)?;
    for (x, y) in pins {
        stick(&mut image, x, y, pin, edge);
    }
    Ok(image)
}

/// A pin in big pixels, like the rest of still. Its tip is on the place.
fn stick(image: &mut RgbImage, x: f64, y: f64, pin: [u8; 3], edge: [u8; 3]) {
    const PIN: [&str; 11] =
        ["..#####..", ".#ooooo#.", "#ooooooo#", "#oo###oo#", "#oo###oo#", "#oo###oo#", "#ooooooo#", ".#ooooo#.", "..#ooo#..", "...#o#...", "....#...."];
    let size = i64::from((image.width() / 300).max(1));
    let (left, top) = ((x * f64::from(image.width())) as i64 - size * 9 / 2, (y * f64::from(image.height())) as i64 - size * 11);
    for (at, row) in PIN.iter().enumerate() {
        for (along, dot) in row.bytes().enumerate().filter(|(_, dot)| *dot != b'.') {
            for (dx, dy) in (0..size).flat_map(|dx| (0..size).map(move |dy| (dx, dy))) {
                let (x, y) = (left + along as i64 * size + dx, top + at as i64 * size + dy);
                if (0..i64::from(image.width())).contains(&x) && (0..i64::from(image.height())).contains(&y) {
                    image.put_pixel(x as u32, y as u32, Rgb(if dot == b'o' { pin } else { edge }));
                }
            }
        }
    }
}

/// One page of a stranger's PDF, and how many there are. It is drawn in the sandbox videos use:
/// no network, and none of the person's files.
pub fn page(pdf: &[u8], number: usize) -> Result<(RgbImage, usize)> {
    page_by(&me()?, pdf, number)
}

pub fn page_by(exe: &Path, pdf: &[u8], number: usize) -> Result<(RgbImage, usize)> {
    let path = crate::voice::private_file("still-page")?;
    let file = std::fs::OpenOptions::new().read(true).write(true).open(&path);
    std::fs::remove_file(&path)?;
    let mut file = file?;
    file.write_all(pdf)?;
    file.rewind()?;
    let child = Command::new("/usr/bin/sandbox-exec")
        .args(["-D", &format!("EXE={}", exe.display()), "-p", SANDBOX])
        .arg(exe)
        .args(["--helper", &format!("page{number}")])
        .env_clear()
        .current_dir("/")
        .stdin(file)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut child = Stop(child);
    let mut output = BufReader::new(child.0.stdout.take().context("helper output")?.take(MOST_PAGE));
    let mut line = String::new();
    output.read_line(&mut line)?;
    let sizes: Vec<u32> = line.split_whitespace().map(str::parse).collect::<Result<_, _>>()?;
    let [pages, w, h] = sizes[..] else { bail!("still cannot show this PDF. s saves it") };
    if w == 0 || h == 0 || w > PAGE.0 || h > PAGE.1 {
        bail!("still cannot show this PDF. s saves it");
    }
    let mut pixels = vec![0; (w * h * 3) as usize];
    output.read_exact(&mut pixels)?;
    Ok((RgbImage::from_raw(w, h, pixels).context("page size")?, pages as usize))
}

/// Where the sign-in window finds the browser name to use.
const AGENT: &str = "STILL_SIGN_IN_AGENT";

/// The open sign-in window. Dropping it closes the window.
pub struct SignIn {
    _child: Stop,
    done: mpsc::Receiver<Option<Value>>,
}

impl SignIn {
    /// `agent` is the browser name the window gives the site, already checked by `login::agent`.
    pub fn open(net: Net, agent: Option<&str>) -> Result<Self> {
        if cfg!(test) {
            bail!("a test opens no window");
        }
        // The helper ends when its input does, so it cannot outlive still.
        let mut command = Command::new(me()?);
        command.args(["--helper", net.slug()]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        command.env_remove(AGENT);
        if let Some(agent) = agent {
            command.env(AGENT, agent);
        }
        let child = command.spawn()?;
        let mut child = Stop(child);
        let output = child.0.stdout.take().context("helper output")?;
        let (say, done) = mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = BufReader::new(output.take(16 * 1024)).read_line(&mut line);
            say.send(crate::login::from_window(net, &line))
        });
        Ok(Self { _child: child, done })
    }

    /// None while the window is open. Then the login, or nothing if the person closed it.
    pub fn poll(&self, wait: Duration) -> Option<Option<Value>> {
        match self.done.recv_timeout(wait) {
            Ok(login) => Some(login),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            Err(mpsc::RecvTimeoutError::Disconnected) => Some(None),
        }
    }
}

/// What the other process does.
#[cfg(not(target_os = "macos"))]
pub fn serve(_: &str) -> Result<()> {
    bail!("this needs macOS")
}

#[cfg(target_os = "macos")]
pub use mac::serve;

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::{sel, MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSBitmapImageFileType, NSBitmapImageRep, NSEventMask, NSEventModifierFlags, NSMenu,
        NSMenuItem, NSWindow, NSWindowStyleMask,
    };
    use objc2_core_foundation::CFData;
    use objc2_core_graphics::{CGBitmapContextCreate, CGColorSpace, CGContext, CGDataProvider, CGImageAlphaInfo, CGPDFBox, CGPDFDocument, CGPDFPage};
    use objc2_core_location::CLLocationCoordinate2D;
    use objc2_foundation::{NSArray, NSDate, NSDefaultRunLoopMode, NSDictionary, NSError, NSHTTPCookie, NSPoint, NSRect, NSRunLoop, NSSize, NSString, NSURLRequest, NSURL};
    use objc2_map_kit::{MKCoordinateRegion, MKCoordinateSpan, MKMapSnapshot, MKMapSnapshotOptions, MKMapSnapshotter};
    use objc2_web_kit::{WKWebView, WKWebViewConfiguration, WKWebsiteDataStore};
    use std::cell::{Cell, RefCell};
    use std::ptr::NonNull;
    use std::rc::Rc;
    use std::time::Instant;

    pub fn serve(what: &str) -> Result<()> {
        match what {
            "map" => draw_map(),
            "instagram" => sign_in(Net::Instagram),
            "messenger" => sign_in(Net::Messenger),
            _ => draw_page(what.strip_prefix("page").context("no such helper")?.parse()?),
        }
    }

    fn draw_map() -> Result<()> {
        let mut line = String::new();
        std::io::stdin().read_line(&mut line)?;
        let ask: Value = serde_json::from_str(&line)?;
        let number = |name: &str| ask[name].as_f64().context("a map needs numbers");
        let region = MKCoordinateRegion {
            center: CLLocationCoordinate2D { latitude: number("lat")?, longitude: number("lon")? },
            span: MKCoordinateSpan { latitudeDelta: number("span")?.min(160.0), longitudeDelta: number("wide")?.min(340.0) },
        };
        let spots: Vec<Spot> = serde_json::from_value(ask["spots"].clone())?;
        let (w, h) = (f64::from(MAP.0), f64::from(MAP.1));
        let answer: Rc<RefCell<Option<Option<Vec<u8>>>>> = Rc::default();
        let told = Rc::clone(&answer);
        // SAFETY: everything here runs on the main thread, where the snapshotter also answers.
        unsafe {
            let options = MKMapSnapshotOptions::new();
            options.setRegion(region);
            options.setSize(NSSize::new(w, h));
            let snapshotter = MKMapSnapshotter::initWithOptions(objc2::AnyThread::alloc(), &options);
            let done = RcBlock::new(move |shot: *mut MKMapSnapshot, _: *mut NSError| {
                *told.borrow_mut() = Some(shot.as_ref().and_then(|shot| {
                    let pins: Vec<[f64; 2]> = spots
                        .iter()
                        .map(|&(lat, lon)| shot.pointForCoordinate(CLLocationCoordinate2D { latitude: f64::from(lat) / 1e6, longitude: f64::from(lon) / 1e6 }))
                        .map(|at| [at.x / w, 1.0 - at.y / h])
                        .collect();
                    let bitmap = NSBitmapImageRep::imageRepWithData(&*shot.image().TIFFRepresentation()?)?;
                    let png = bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new())?;
                    Some([format!("{}\n", json!(pins)).into_bytes(), png.to_vec()].concat())
                }));
            });
            snapshotter.startWithCompletionHandler(RcBlock::as_ptr(&done));
            let began = Instant::now();
            while answer.borrow().is_none() && began.elapsed() < Duration::from_secs(20) {
                NSRunLoop::currentRunLoop().runMode_beforeDate(NSDefaultRunLoopMode, &NSDate::dateWithTimeIntervalSinceNow(0.1));
            }
        }
        let bytes = answer.borrow_mut().take().flatten().context("no map came")?;
        Ok(std::io::stdout().write_all(&bytes)?)
    }

    fn draw_page(number: usize) -> Result<()> {
        let mut pdf = Vec::new();
        std::io::stdin().read_to_end(&mut pdf)?;
        let provider = CGDataProvider::with_cf_data(Some(&CFData::from_bytes(&pdf)));
        let document = CGPDFDocument::with_provider(provider.as_deref()).context("not a PDF")?;
        let pages = CGPDFDocument::number_of_pages(Some(&document));
        let page = CGPDFDocument::page(Some(&document), number).context("no such page")?;
        let size = CGPDFPage::box_rect(Some(&page), CGPDFBox::CropBox).size;
        let (mut w, mut h) = (size.width, size.height);
        if CGPDFPage::rotation_angle(Some(&page)) % 180 != 0 {
            (w, h) = (h, w);
        }
        let grow = (f64::from(PAGE.0) / w).min(f64::from(PAGE.1) / h);
        if !grow.is_finite() || grow <= 0.0 {
            bail!("the page has no size");
        }
        let (wide, high) = (((w * grow) as usize).max(1), ((h * grow) as usize).max(1));
        // Paper is white.
        let mut pixels = vec![255u8; wide * high * 4];
        let space = CGColorSpace::new_device_rgb().context("colors")?;
        // SAFETY: `pixels` is `high` rows of `wide * 4` bytes, and it outlives the context.
        let context = unsafe { CGBitmapContextCreate(pixels.as_mut_ptr().cast(), wide, high, 8, wide * 4, Some(&space), CGImageAlphaInfo::PremultipliedLast.0) };
        let context = context.context("no room for the page")?;
        // Apple's own fitting never enlarges, so the page is fitted at its size and scaled.
        CGContext::scale_ctm(Some(&context), grow, grow);
        let fit = CGPDFPage::drawing_transform(Some(&page), CGPDFBox::CropBox, NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(w, h)), 0, true);
        CGContext::concat_ctm(Some(&context), fit);
        CGContext::draw_pdf_page(Some(&context), Some(&page));
        drop(context);
        let mut out = format!("{pages} {wide} {high}\n").into_bytes();
        out.extend(pixels.as_chunks::<4>().0.iter().flat_map(|pixel| [pixel[0], pixel[1], pixel[2]]));
        Ok(std::io::stdout().write_all(&out)?)
    }

    /// The network's own page, in a browser that forgets everything when it closes. Nothing is
    /// read but the cookies `login.rs` names, and only once the page is past its questions.
    fn sign_in(net: Net) -> Result<()> {
        let main = MainThreadMarker::new().context("main thread")?;
        std::thread::spawn(|| {
            let _ = std::io::stdin().read_to_end(&mut Vec::new());
            std::process::exit(0);
        });
        let (site, start) = match net {
            Net::Messenger => ("facebook.com", "https://www.facebook.com/login"),
            Net::Instagram => ("instagram.com", "https://www.instagram.com/accounts/login/"),
            Net::WhatsApp | Net::Signal | Net::SimpleX => return Err(anyhow::anyhow!("this network does not sign in in a browser")),
        };
        let app = NSApplication::sharedApplication(main);
        app.setActivationPolicy(NSApplicationActivationPolicy::Regular);
        app.setMainMenu(Some(&menu(main)));
        // SAFETY: AppKit and WebKit are used on the main thread only, and the window is not released by closing.
        let (window, web, cookies) = unsafe {
            let setup = WKWebViewConfiguration::new(main);
            let store = WKWebsiteDataStore::nonPersistentDataStore(main);
            setup.setWebsiteDataStore(&store);
            // What Safari adds. Without it the page thinks this is an app's built-in browser.
            setup.setApplicationNameForUserAgent(Some(&NSString::from_str("Version/18.0 Safari/605.1.15")));
            // The bridge's own browser name, checked again, so the site sees one browser from login on.
            let agent = std::env::var(AGENT).ok().and_then(|name| crate::login::agent(&name));
            let frame = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(520.0, 760.0));
            let web = WKWebView::initWithFrame_configuration(WKWebView::alloc(main), frame, &setup);
            if let Some(agent) = agent {
                web.setCustomUserAgent(Some(&NSString::from_str(&agent)));
            }
            let style = NSWindowStyleMask::Titled | NSWindowStyleMask::Closable | NSWindowStyleMask::Resizable;
            let window = NSWindow::initWithContentRect_styleMask_backing_defer(NSWindow::alloc(main), frame, style, NSBackingStoreType::Buffered, false);
            window.setReleasedWhenClosed(false);
            window.setContentView(Some(&web));
            let url = NSURL::URLWithString(&NSString::from_str(start)).context("address")?;
            web.loadRequest(&NSURLRequest::requestWithURL(&url));
            (window, web, store.httpCookieStore())
        };
        window.center();
        window.makeKeyAndOrderFront(None);
        app.finishLaunching();
        #[allow(deprecated)]
        app.activateIgnoringOtherApps(true);
        let found: Rc<RefCell<Option<Value>>> = Rc::default();
        let busy = Rc::new(Cell::new(false));
        let mut looked = Instant::now();
        while window.isVisible() || window.isMiniaturized() {
            // SAFETY: the mode is a constant from Foundation.
            let event = unsafe {
                let until = NSDate::dateWithTimeIntervalSinceNow(0.2);
                app.nextEventMatchingMask_untilDate_inMode_dequeue(NSEventMask::Any, Some(&until), NSDefaultRunLoopMode, true)
            };
            if let Some(event) = event {
                app.sendEvent(&event);
            }
            if let Some(login) = found.borrow_mut().take() {
                println!("{login}");
                return Ok(());
            }
            if looked.elapsed() < Duration::from_millis(500) || busy.get() {
                continue;
            }
            looked = Instant::now();
            // SAFETY: main thread, as above.
            let Some(url) = (unsafe { web.URL() }) else { continue };
            let host = url.host().map_or(String::new(), |host| host.to_string());
            let path = url.path().map_or(String::new(), |path| path.to_string());
            // The address is the one thing that tells a real page from a copy.
            window.setTitle(&NSString::from_str(&format!("still: sign in at {host}")));
            if !crate::login::past_questions(site, &host, &path) {
                continue;
            }
            busy.set(true);
            let (found, busy) = (Rc::clone(&found), Rc::clone(&busy));
            let read = RcBlock::new(move |all: NonNull<NSArray<NSHTTPCookie>>| {
                // SAFETY: WebKit hands over a live array for the length of this call.
                let all: &NSArray<NSHTTPCookie> = unsafe { all.as_ref() };
                let ours = all.iter().filter(|cookie| crate::login::belongs(site, cookie.domain().to_string().trim_start_matches('.')));
                *found.borrow_mut() = crate::login::pick(net, &ours.map(|cookie| (cookie.name().to_string(), cookie.value().to_string())).collect::<Vec<_>>());
                busy.set(false);
            });
            // SAFETY: main thread, as above.
            unsafe { cookies.getAllCookies(&read) };
        }
        Ok(())
    }

    /// Only so that paste, copy, select all, and close work in the window.
    fn menu(main: MainThreadMarker) -> Retained<NSMenu> {
        let item = |title: &str, action, key: &str| {
            // SAFETY: these are AppKit's own actions, sent to whatever has the keyboard.
            unsafe { NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(main), &NSString::from_str(title), action, &NSString::from_str(key)) }
        };
        let bar = NSMenu::new(main);
        for (title, items) in [
            ("still", vec![("Cancel", sel!(performClose:), "w"), ("Cancel and Close", sel!(performClose:), "q")]),
            ("Edit", vec![("Cut", sel!(cut:), "x"), ("Copy", sel!(copy:), "c"), ("Paste", sel!(paste:), "v"), ("Select All", sel!(selectAll:), "a")]),
        ] {
            let (top, menu) = (item(title, None, ""), NSMenu::new(main));
            menu.setTitle(&NSString::from_str(title));
            for (title, action, key) in items {
                let entry = item(title, Some(action), key);
                entry.setKeyEquivalentModifierMask(NSEventModifierFlags::Command);
                menu.addItem(&entry);
            }
            top.setSubmenu(Some(&menu));
            bar.addItem(&top);
        }
        bar
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_map_stays_on_earth() {
        assert_eq!(spot(-33.86, 151.21), Some((-33_860_000, 151_210_000)));
        for (lat, lon) in [(0.0, 0.0), (91.0, 0.0), (1.0, 181.0), (f64::NAN, 1.0), (1.0, f64::INFINITY)] {
            assert_eq!(spot(lat, lon), None, "{lat} {lon}");
        }
        assert_eq!(View::around(&[]), None);
        let one = View::around(&[(35_000_000, 135_700_000)]).unwrap();
        assert!(one.zoom(true).span < one.span && one.pan(1, 0).lon > one.lon && one.pan(0, -1).lat < one.lat);
        let two = View::around(&[(35_000_000, 135_700_000), (35_700_000, 139_700_000)]).unwrap();
        assert!(two.span * two.stretch() > 4.0 && two.lon > 137.0, "both places fit: {two:?}");
        let mut east = View::around(&[(0, 179_900_000)]).unwrap();
        for _ in 0..200 {
            east = east.pan(1, 1).zoom(false);
            assert!(east.lat.abs() <= 80.0 && east.lon.abs() <= 180.0 && east.span <= 120.0);
        }
    }
}
