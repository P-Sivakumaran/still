//! The helper on Windows. Maps are put together from OpenStreetMap's pictures, PDFs are drawn by
//! Windows, and signing in uses the WebView2 that comes with it.

use super::*;
use crate::media::Site;
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use image::{DynamicImage, ImageFormat};
use std::io::Cursor;
use std::sync::Mutex;

#[path = "windows/sign_in.rs"]
mod sign_in;

pub fn serve(what: &str) -> Result<()> {
    match what {
        "map" => draw_map(),
        "instagram" => sign_in::open(Net::Instagram),
        "messenger" => sign_in::open(Net::Messenger),
        _ => draw_page(what.strip_prefix("page").context("no such helper")?.parse()?),
    }
}

/// OpenStreetMap asks programs to say who they are.
const AGENT: &str = concat!("still/", env!("CARGO_PKG_VERSION"), " (+https://github.com/P-Sivakumaran/still)");
const TILES: &str = "tile.openstreetmap.org";
const SIDE: i64 = 256;
const MOST_TILE: usize = 512 * 1024;
/// The deepest zoom there is.
const DEEPEST: i32 = 19;
/// OpenStreetMap asks programs to keep what they got. still does, in memory, until it closes.
const MOST_KEPT: usize = 240;
static KEPT: Mutex<Vec<(String, String)>> = Mutex::new(Vec::new());

/// The part of the world in one picture, in pixels of a map that is `SIDE << zoom` across.
struct Sheet {
    zoom: i32,
    left: f64,
    top: f64,
    w: u32,
    h: u32,
}

impl Sheet {
    fn new(ask: &Value) -> Result<Self> {
        let number = |name: &str| ask[name].as_f64().context("a map needs numbers");
        let (lat, lon, wide) = (number("lat")?, number("lon")?, number("wide")?.clamp(0.0001, 340.0));
        // The zoom whose pictures are closest to the size asked for, or a little larger.
        let zoom = ((360.0 * f64::from(MAP.0) / wide / SIDE as f64).log2() + 0.3).floor().clamp(1.0, f64::from(DEEPEST)) as i32;
        let mut sheet = Self { zoom, left: 0.0, top: 0.0, w: 0, h: 0 };
        let across = wide / 360.0 * sheet.world();
        let (w, h) = (across, across * f64::from(MAP.1) / f64::from(MAP.0));
        let (x, y) = sheet.at(lat, lon);
        (sheet.left, sheet.top, sheet.w, sheet.h) = (x - w / 2.0, y - h / 2.0, (w.round() as u32).max(1), (h.round() as u32).max(1));
        Ok(sheet)
    }

    fn world(&self) -> f64 {
        (SIDE << self.zoom) as f64
    }

    /// Web Mercator, which these pictures are drawn in.
    fn at(&self, lat: f64, lon: f64) -> (f64, f64) {
        let lat = lat.clamp(-85.0, 85.0).to_radians();
        let up = (lat.tan() + 1.0 / lat.cos()).ln() / std::f64::consts::PI;
        ((lon + 180.0) / 360.0 * self.world(), (1.0 - up) / 2.0 * self.world())
    }

    /// Where a place is in the picture, from 0 to 1. The world goes round, so it takes the nearer way.
    fn share(&self, (lat, lon): Spot) -> [f64; 2] {
        let (x, y) = self.at(f64::from(lat) / 1e6, f64::from(lon) / 1e6);
        let middle = self.left + f64::from(self.w) / 2.0;
        let x = x - ((x - middle) / self.world()).round() * self.world();
        [(x - self.left) / f64::from(self.w), (y - self.top) / f64::from(self.h)]
    }

    /// Each picture it needs: its name on the site, and where its corner goes.
    fn tiles(&self) -> Vec<(String, i64, i64)> {
        let (left, top, most) = (self.left.floor() as i64, self.top.floor() as i64, 1i64 << self.zoom);
        let steps = |from: i64, long: u32| from.div_euclid(SIDE)..=(from + i64::from(long) - 1).div_euclid(SIDE);
        steps(top, self.h)
            .filter(|y| (0..most).contains(y))
            .flat_map(|y| steps(left, self.w).map(move |x| (format!("{}/{}/{y}", self.zoom, x.rem_euclid(most)), x * SIDE - left, y * SIDE - top)))
            .collect()
    }
}

/// Puts what is already known into the question, so it is not asked for again.
pub fn lend(ask: &mut Value) {
    let Ok(sheet) = Sheet::new(ask) else { return };
    let kept = KEPT.lock().unwrap();
    let tiles = sheet.tiles();
    let known = kept.iter().filter(|(name, _)| tiles.iter().any(|(wanted, _, _)| wanted == name));
    ask["have"] = known.map(|(name, tile)| (name.clone(), json!(tile))).collect::<serde_json::Map<_, _>>().into();
}

/// Takes the new pictures out of the answer, and leaves the pins. They are not opened here.
pub fn keep(said: &mut Value) {
    let mut kept = KEPT.lock().unwrap();
    if let Some(Value::Object(tiles)) = said.get_mut("tiles").map(Value::take) {
        kept.extend(tiles.into_iter().filter_map(|(name, tile)| Some((name, tile.as_str()?.to_string()))));
    }
    let extra = kept.len().saturating_sub(MOST_KEPT);
    kept.drain(..extra);
    let pins = said["pins"].take();
    *said = pins;
}

fn draw_map() -> Result<()> {
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    let ask: Value = serde_json::from_str(&line)?;
    let sheet = Sheet::new(&ask)?;
    let spots: Vec<Spot> = serde_json::from_value(ask["spots"].clone())?;
    let tiles = sheet.tiles();
    let missing: Vec<String> = {
        let mut names: Vec<_> = tiles.iter().map(|(name, _, _)| name.clone()).filter(|name| ask["have"][name].is_null()).collect();
        names.sort();
        names.dedup();
        names
    };
    // Two connections at most, as they ask.
    let new: Vec<(String, Vec<u8>)> = std::thread::scope(|scope| {
        let halves: Vec<_> = missing
            .chunks(missing.len().div_ceil(2).max(1))
            .map(|names| {
                scope.spawn(move || -> Result<Vec<_>> {
                    let mut site = Site::open(TILES, AGENT)?;
                    names.iter().map(|name| Ok((name.clone(), site.get(&format!("/{name}.png"), MOST_TILE)?))).collect()
                })
            })
            .collect();
        halves.into_iter().map(|half| half.join().map_err(|_| anyhow::anyhow!("no map came"))?).collect::<Result<Vec<_>>>().map(|halves| halves.concat())
    })?;
    let mut picture = RgbImage::from_pixel(sheet.w, sheet.h, Rgb([170, 211, 223]));
    for (name, x, y) in &tiles {
        let old = ask["have"][name].as_str().and_then(|tile| STANDARD.decode(tile).ok());
        let Some(tile) = old.or_else(|| new.iter().find(|(new, _)| new == name).map(|(_, tile)| tile.clone())) else { continue };
        let tile = crate::preview::decode_photo(&tile)?;
        image::imageops::replace(&mut picture, &tile, *x, *y);
    }
    credit(&mut picture, "© OpenStreetMap contributors");
    let pins: Vec<[f64; 2]> = spots.iter().map(|spot| sheet.share(*spot)).collect();
    let new: serde_json::Map<String, Value> = new.into_iter().map(|(name, tile)| (name, json!(STANDARD.encode(tile)))).collect();
    let mut out = format!("{}\n", json!({"pins": pins, "tiles": new})).into_bytes();
    let mut png = Cursor::new(Vec::new());
    DynamicImage::from(picture).write_to(&mut png, ImageFormat::Png)?;
    out.extend(png.into_inner());
    Ok(std::io::stdout().write_all(&out)?)
}

/// Who made the map, in the corner, as its license asks.
fn credit(picture: &mut RgbImage, text: &str) {
    let big = (picture.width() / 600).max(1);
    let glyphs: Vec<_> = text.chars().filter_map(unifont::get_glyph).collect();
    let (w, h) = ((glyphs.len() as u32 * 8 + 8) * big, 20 * big);
    let (Some(left), Some(top)) = (picture.width().checked_sub(w), picture.height().checked_sub(h)) else { return };
    for (x, y) in (0..w).flat_map(|x| (0..h).map(move |y| (x, y))) {
        let (gx, gy) = ((x / big).wrapping_sub(4), (y / big).wrapping_sub(2));
        let ink = gy < 16 && glyphs.get((gx / 8) as usize).is_some_and(|glyph| gx < w && glyph.get_pixel((gx % 8) as usize, gy as usize));
        picture.put_pixel(left + x, top + y, Rgb(if ink { [40; 3] } else { [240; 3] }));
    }
}

fn draw_page(number: usize) -> Result<()> {
    use windows::Data::Pdf::{PdfDocument, PdfPageRenderOptions};
    use windows::Storage::Streams::{DataReader, DataWriter, InMemoryRandomAccessStream};
    let mut pdf = Vec::new();
    std::io::stdin().read_to_end(&mut pdf)?;
    let input = InMemoryRandomAccessStream::new()?;
    let writer = DataWriter::CreateDataWriter(&input)?;
    writer.WriteBytes(&pdf)?;
    writer.StoreAsync()?.get()?;
    writer.DetachStream()?;
    input.Seek(0)?;
    let document = PdfDocument::LoadFromStreamAsync(&input)?.get()?;
    let pages = document.PageCount()?;
    let at = u32::try_from(number)?.checked_sub(1).filter(|at| *at < pages).context("no such page")?;
    let page = document.GetPage(at)?;
    let size = page.Size()?;
    let (w, h) = (f64::from(size.Width), f64::from(size.Height));
    let grow = (f64::from(PAGE.0) / w).min(f64::from(PAGE.1) / h);
    if !grow.is_finite() || grow <= 0.0 {
        bail!("the page has no size");
    }
    let (wide, high) = (((w * grow).round() as u32).clamp(1, PAGE.0), ((h * grow).round() as u32).clamp(1, PAGE.1));
    let look = PdfPageRenderOptions::new()?;
    look.SetDestinationWidth(wide)?;
    look.SetDestinationHeight(high)?;
    let output = InMemoryRandomAccessStream::new()?;
    page.RenderWithOptionsToStreamAsync(&output, &look)?.get()?;
    let long = u32::try_from(output.Size()?)?;
    let reader = DataReader::CreateDataReader(&output.GetInputStreamAt(0)?)?;
    reader.LoadAsync(long)?.get()?;
    let mut png = vec![0; long as usize];
    reader.ReadBytes(&mut png)?;
    let picture = image::load_from_memory_with_format(&png, ImageFormat::Png)?;
    // Windows may count in units of the screen it finds, and not in pixels.
    let picture = if (picture.width(), picture.height()) == (wide, high) { picture } else { picture.resize_exact(wide, high, image::imageops::FilterType::Triangle) };
    let mut out = format!("{pages} {wide} {high}\n").into_bytes();
    out.extend(picture.into_rgb8().into_raw());
    Ok(std::io::stdout().write_all(&out)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(lat: f64, lon: f64, wide: f64) -> Value {
        json!({"lat": lat, "lon": lon, "wide": wide})
    }

    #[test]
    fn a_map_is_covered_and_its_pin_is_on_the_place() {
        for (lat, lon, wide) in [(-35.3, 149.13, 0.02), (0.0, 179.99, 3.0), (80.0, -179.0, 340.0), (51.5, 0.0, 0.0015)] {
            let sheet = Sheet::new(&ask(lat, lon, wide)).unwrap();
            assert!((700..1600).contains(&sheet.w) || sheet.zoom == DEEPEST, "{lat} {lon}: {} wide", sheet.w);
            assert!(sheet.tiles().len() <= 48, "{} pictures", sheet.tiles().len());
            let [x, y] = sheet.share((((lat * 1e6) as i32), ((lon * 1e6) as i32)));
            assert!((x - 0.5).abs() < 0.01 && (y - 0.5).abs() < 0.01, "{lat} {lon}: {x} {y}");
        }
        let sheet = Sheet::new(&ask(0.0, 0.0, 0.1)).unwrap();
        let covered = |x: i64, y: i64| sheet.tiles().iter().any(|(_, left, top)| (*left..left + SIDE).contains(&x) && (*top..top + SIDE).contains(&y));
        assert!(covered(0, 0) && covered(i64::from(sheet.w) - 1, i64::from(sheet.h) - 1));
    }

    #[test]
    fn a_picture_is_asked_for_once() {
        let mut question = ask(10.0, 10.0, 0.1);
        let name = Sheet::new(&question).unwrap().tiles()[0].0.clone();
        let mut said = json!({"pins": [[0.5, 0.5]], "tiles": {name.clone(): "AAAA"}});
        keep(&mut said);
        assert_eq!(said, json!([[0.5, 0.5]]));
        lend(&mut question);
        assert_eq!(question["have"][&name], "AAAA");
    }
}
