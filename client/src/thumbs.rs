//! Thumbnails for photo rows: fetched from the homeserver, cached beside the database.
//!
//! Only a plain, prefetchable photo is ever requested. View-once and encrypted
//! photos are skipped before a connection is made. The cache holds image bytes
//! only, named by the SHA-256 of the mxc uri, so a hostile media id never
//! becomes a path. The access token is not written anywhere.

use crate::media;
use crate::parse::{Bytes, Item, Kind};
use crate::preview;
use anyhow::{Context, Result};
use image::RgbImage;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Decoded photo stills by event id. A photo that is missing here keeps its gradient.
pub type Stills = HashMap<String, RgbImage>;

const WAIT: Duration = Duration::from_secs(5);
const MAX_BYTES: usize = 8 * 1024 * 1024;
/// A dead server or a bad token is not asked again for every photo in the room.
const GIVE_UP: usize = 3;
/// How long the first paint may wait for cached stills. The rest arrive on the feed.
const FIRST_PAINT: Duration = Duration::from_millis(100);

#[derive(Clone)]
pub struct Homeserver {
    base: String,
    token: String,
    roots_pem: Option<Vec<u8>>,
}

impl Homeserver {
    pub fn new(base: String, token: String, roots_pem: Option<Vec<u8>>) -> Result<Self> {
        media::check_homeserver(&base)?;
        Ok(Self { base, token, roots_pem })
    }
}

/// The mxc uri to request for this row, or none when it must not be requested.
/// `prefetch` is false for view-once, and it is true for encrypted media, so both are checked.
fn wanted(item: &Item) -> Option<&str> {
    if item.kind == Kind::Photo && item.prefetch && item.bytes == Bytes::Remote { item.mxc.as_deref() } else { None }
}

/// `--photo FILE` is for the first photo row only.
pub fn first_photo(items: &[Item], photo: Option<&RgbImage>) -> Stills {
    let first = items.iter().find(|item| item.kind == Kind::Photo);
    first.zip(photo).map(|(item, photo)| (item.event_id.clone(), photo.clone())).into_iter().collect()
}

/// Every still, waiting for each fetch. Used when one frame is written to a file.
/// Rows already in `stills` are left alone.
pub fn load_all(items: &[Item], mut stills: Stills, cache: Option<&Path>, home: Option<&Homeserver>) -> Stills {
    clean(cache, items);
    let have = stills.keys().cloned().collect();
    let problems = walk(items, cache, home, &have, |id, still| {
        stills.insert(id, still);
        true
    });
    if let Some(problems) = problems {
        eprintln!("still: {problems}");
    }
    stills
}

/// The newest cached stills at once, and a feed that brings the others while the screen is open.
pub fn open(items: &[Item], mut stills: Stills, cache: Option<PathBuf>, home: Option<Homeserver>) -> (Stills, Feed) {
    clean(cache.as_deref(), items);
    let started = Instant::now();
    let have = stills.keys().cloned().collect();
    walk(items, cache.as_deref(), None, &have, |id, still| {
        stills.insert(id, still);
        started.elapsed() < FIRST_PAINT
    });
    let have: HashSet<String> = stills.keys().cloned().collect();
    let items = items.to_vec();
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let problems = walk(&items, cache.as_deref(), home.as_ref(), &have, |id, still| {
            sender.send(Landed::Still(id, still)).is_ok()
        });
        if let Some(problems) = problems {
            let _ = sender.send(Landed::Problems(problems));
        }
    });
    (stills, Feed { receiver, live: true, problems: None })
}

enum Landed {
    Still(String, RgbImage),
    Problems(String),
}

/// Stills that arrive after the first paint. Problems are held until the feed is
/// dropped, because a line on stderr would tear the terminal screen.
pub struct Feed {
    receiver: mpsc::Receiver<Landed>,
    live: bool,
    problems: Option<String>,
}

impl Feed {
    /// False once every still has been handed over.
    pub fn live(&self) -> bool {
        self.live
    }

    /// Whatever has landed since the last call. Never waits.
    pub fn drain(&mut self) -> Vec<(String, RgbImage)> {
        let mut landed = Vec::new();
        while self.live {
            match self.receiver.try_recv() {
                Ok(Landed::Still(id, still)) => landed.push((id, still)),
                Ok(Landed::Problems(problems)) => self.problems = Some(problems),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => self.live = false,
            }
        }
        landed
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        self.drain();
        if let Some(problems) = &self.problems {
            eprintln!("still: {problems}");
        }
    }
}

/// Newest first: the cache, then the homeserver. `land` returns false to stop.
/// Returns one line about what went wrong. A failed photo keeps its gradient.
///
/// shortcut: every still stays in memory, up to 230 KB each. Drop the ones far from the
/// visible rows when a room holds thousands of photos.
fn walk(
    items: &[Item],
    cache: Option<&Path>,
    home: Option<&Homeserver>,
    have: &HashSet<String>,
    mut land: impl FnMut(String, RgbImage) -> bool,
) -> Option<String> {
    let mut missed = HashSet::new();
    let mut in_a_row = 0;
    let mut first_error = None;
    let mut cache_error = None;
    for item in items.iter().rev().filter(|item| !have.contains(&item.event_id)) {
        if let Some(still) = item.thumb.as_deref().filter(|_| item.kind == Kind::Photo).and_then(|bytes| preview::decode_thumbnail(bytes).ok()) {
            if !land(item.event_id.clone(), still) {
                break;
            }
            continue;
        }
        let Some(uri) = wanted(item) else { continue };
        let cached = cache
            .and_then(|dir| fs::read(dir.join(cache_name(uri))).ok())
            .and_then(|bytes| preview::decode_thumbnail(&bytes).ok());
        let still = match (cached, home) {
            (Some(still), _) => still,
            (None, Some(home)) if in_a_row < GIVE_UP && !missed.contains(uri) => match fetch(uri, home) {
                Ok((bytes, still)) => {
                    in_a_row = 0;
                    if let Some(Err(err)) = cache.map(|dir| save(dir, &cache_name(uri), &bytes)) {
                        cache_error.get_or_insert_with(|| format!("{err:#}"));
                    }
                    still
                }
                Err(err) => {
                    // A deleted photo says nothing about the next one.
                    if err.to_string() != "media download status 404" {
                        in_a_row += 1;
                    }
                    missed.insert(uri);
                    first_error.get_or_insert_with(|| format!("{err:#}"));
                    continue;
                }
            },
            _ => continue,
        };
        if !land(item.event_id.clone(), still) {
            break;
        }
    }
    let fetch_line = first_error.map(|err| {
        let stopped = if in_a_row >= GIVE_UP { ", then stopped asking" } else { "" };
        format!("{} thumbnail(s) not fetched{stopped}, first: {err}", missed.len())
    });
    let cache_line = cache_error.map(|err| format!("thumbnails not cached: {err}"));
    let lines: Vec<String> = fetch_line.into_iter().chain(cache_line).collect();
    (!lines.is_empty()).then(|| lines.join("; "))
}

fn fetch(uri: &str, home: &Homeserver) -> Result<(Vec<u8>, RgbImage)> {
    let mxc = media::parse_mxc(uri).context("not an mxc uri")?;
    let url = format!("{}{}", home.base.trim_end_matches('/'), media::thumbnail_query(&mxc));
    let bytes = media::http_get_capped(&url, &home.token, WAIT, home.roots_pem.as_deref(), MAX_BYTES)?;
    let still = preview::decode_thumbnail(&bytes)?;
    Ok((bytes, still))
}

fn clean(cache: Option<&Path>, items: &[Item]) {
    if let Some(Err(err)) = cache.map(|dir| prune(dir, items)) {
        eprintln!("still: thumbnail cache not cleaned: {err:#}");
    }
}

/// `still.db` keeps its thumbnails in `still.db.thumbs`.
pub fn cache_dir(db: &Path) -> PathBuf {
    let mut name = db.as_os_str().to_owned();
    name.push(".thumbs");
    PathBuf::from(name)
}

fn cache_name(uri: &str) -> String {
    Sha256::digest(uri.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Written under a temporary name first, so a reader never sees half a file.
fn save(dir: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
        builder.mode(0o700);
        options.mode(0o600);
    }
    builder.create(dir).with_context(|| format!("create {}", dir.display()))?;
    let part = dir.join(format!("{name}.{}.part", std::process::id()));
    let written = options.open(&part).and_then(|mut file| file.write_all(bytes));
    if let Err(err) = written.and_then(|()| fs::rename(&part, dir.join(name))) {
        let _ = fs::remove_file(&part);
        return Err(err).with_context(|| format!("write {}", dir.display()));
    }
    Ok(())
}

/// A redacted photo, or one edited to view-once, loses its cached thumbnail.
/// Only names this module writes are touched.
fn prune(dir: &Path, items: &[Item]) -> Result<()> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err).with_context(|| format!("read {}", dir.display())),
    };
    let keep: HashSet<String> = items.iter().filter_map(wanted).map(cache_name).collect();
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let ours = name.len() == 64 && name.bytes().all(|byte| byte.is_ascii_hexdigit());
        if ours && !keep.contains(&name) {
            match fs::remove_file(entry.path()) {
                Err(err) if err.kind() != ErrorKind::NotFound => {
                    return Err(err).with_context(|| format!("remove {}", entry.path().display()));
                }
                _ => {}
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Read;
    use std::net::TcpListener;

    fn photos(count: usize) -> Vec<Item> {
        let events: Vec<_> = (0..count)
            .map(|n| {
                json!({
                    "type": "m.room.message", "event_id": format!("$p{n}"), "room_id": "!r:local",
                    "sender": "@a:local", "origin_server_ts": n,
                    "content": {"msgtype": "m.image", "body": "p.png", "url": format!("mxc://local/p{n}")}
                })
            })
            .collect();
        crate::parse::fold(&events)
    }

    /// Answers each connection with `response` once `gate` allows it, and counts them.
    fn serve(response: Vec<u8>, gate: mpsc::Receiver<()>) -> (Homeserver, mpsc::Receiver<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (hit, hits) = mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let _ = stream.read(&mut [0; 2048]);
                let _ = hit.send(());
                let _ = gate.recv();
                let _ = stream.write_all(&response);
            }
        });
        (Homeserver::new(base, "tok".into(), None).unwrap(), hits)
    }

    fn finish(feed: &mut Feed) -> Vec<(String, RgbImage)> {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut landed = Vec::new();
        while feed.live() {
            assert!(Instant::now() < deadline, "the feed did not finish");
            landed.extend(feed.drain());
            std::thread::sleep(Duration::from_millis(5));
        }
        landed
    }

    #[test]
    fn the_screen_opens_before_the_server_answers() {
        let mut png = Vec::new();
        image::DynamicImage::ImageRgb8(RgbImage::from_pixel(4, 3, image::Rgb([1, 2, 3])))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let mut response = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", png.len()).into_bytes();
        response.extend(png);
        let (answer, gate) = mpsc::channel();
        let (home, _hits) = serve(response, gate);
        let (stills, mut feed) = open(&photos(1), Stills::new(), None, Some(home));
        // The server is still holding its answer here, so open() cannot have waited for it.
        assert!(stills.is_empty() && feed.drain().is_empty() && feed.live());
        answer.send(()).unwrap();
        let landed = finish(&mut feed);
        assert_eq!(landed.len(), 1);
        assert_eq!((landed[0].0.as_str(), landed[0].1.get_pixel(0, 0).0), ("$p0", [1, 2, 3]));
    }

    #[test]
    fn a_refused_token_is_tried_three_times_and_an_oversized_body_is_refused() {
        let (_, closed) = mpsc::channel();
        let (home, hits) = serve(b"HTTP/1.1 401 No\r\nContent-Length: 0\r\n\r\n".to_vec(), closed);
        let (_, mut feed) = open(&photos(8), Stills::new(), None, Some(home));
        assert!(finish(&mut feed).is_empty());
        assert_eq!(hits.try_iter().count(), GIVE_UP);
        assert!(feed.problems.as_deref().unwrap().contains("stopped asking"));

        let (_, closed) = mpsc::channel();
        let (home, _hits) = serve([b"HTTP/1.1 200 OK\r\n\r\n".to_vec(), vec![0; 4096]].concat(), closed);
        let err = media::http_get_capped(&home.base, "tok", WAIT, None, 1024).unwrap_err();
        assert!(err.to_string().contains("too large"), "{err}");
    }
}
