//! Made-up chats, so the app can be tried, tested, and pictured without anyone's messages.

use crate::parse::Kind;
use crate::reel::Reel;
use crate::store::Store;
use anyhow::Result;
use base64::Engine;
use serde_json::json;
use std::time::{SystemTime, UNIX_EPOCH};

pub const HOSTILE: &str = "hi\u{1b}]52;c;aGk=\u{7}\u{1b}[2J\u{202e}evil\u{9b}31m";

const NAMES: [&str; 8] = ["Maya", "Climbing crew", "Dad", "Zoë Müller", "Иван", "美咲", "Book club 📚", "Landlord"];
const LINES: [&str; 13] = [
    "Are we still on for Saturday?",
    "Yes! I'll bring the rope and the big thermos. If it rains we can go to the indoor wall instead, they open at nine and it's usually empty until about eleven.",
    "😂😂 perfect",
    "Привет, как дела?",
    "明日は何時に会いますか？",
    "Two things:\n1. tickets are booked\n2. I forgot the snacks",
    "ok 👍🏽",
    "https://example.com/a/very/long/link/that/has/no/spaces/and/keeps/going/until/it/cannot/possibly/fit/on/one/line",
    "Ça marche, à demain ❤️",
    "שלום, מה שלומך?",
    HOSTILE,
    "haha no way",
    "مرحبا، كيف حالك؟",
];

/// A sun over two hills, about the size of WhatsApp's own previews.
pub fn hill(width: u32) -> image::RgbImage {
    let size = width as f32 / 96.0;
    image::RgbImage::from_fn(width, width * 3 / 4, |x, y| {
        let (fx, fy) = (x as f32 / size, y as f32 / size);
        let shade = |base: [f32; 3], k: f32| image::Rgb(base.map(|part| (part * k).clamp(0.0, 255.0) as u8));
        let sun = ((fx - 66.0).powi(2) + (fy - 24.0).powi(2)).sqrt();
        if fy > 52.0 + 9.0 * (fx / 13.0).sin() {
            shade([40.0, 92.0, 58.0], 1.4 - fy / 90.0)
        } else if fy > 40.0 + 12.0 * (fx / 19.0 + 2.0).cos() {
            shade([96.0, 120.0, 150.0], 1.5 - fy / 80.0)
        } else if sun < 11.0 {
            shade([255.0, 232.0, 150.0], 1.0)
        } else {
            shade([250.0, 160.0 + fy, 110.0 + fy], 1.05 - sun / 160.0)
        }
    })
}

/// A made-up town. The demo asks nobody for a real one.
pub fn streets() -> image::RgbImage {
    image::RgbImage::from_fn(900, 600, |x, y| {
        let river = (f64::from(y) - 380.0 - 60.0 * (f64::from(x) / 140.0).sin()).abs();
        let road = (x + y / 5) % 130 < 9 || (y + 900 - x / 7) % 95 < 9;
        let pin = (i64::from(x) - 450).abs() + (i64::from(y) - 285).abs();
        image::Rgb(match () {
            _ if pin < 16 => [226, 70, 50],
            _ if road && (river > 34.0 || x % 260 < 30) => [250, 246, 232],
            _ if river < 34.0 => [126, 178, 214],
            _ if (x / 130 + y / 95) % 5 == 0 => [168, 204, 150],
            _ => [224, 218, 202],
        })
    })
}

/// What a download would bring.
pub fn reel(kind: Kind) -> Option<Reel> {
    match kind {
        Kind::Photo => Some(Reel::still(hill(640))),
        Kind::Gif | Kind::Video => {
            // The sun bounces.
            let frame = |n: i32| {
                let mut image = hill(320);
                let (x, y) = (90, 40 + (n - 6).pow(2) * 2);
                for (dx, dy) in (-14..=14).flat_map(|dx| (-14..=14).map(move |dy| (dx, dy))).filter(|(dx, dy)| dx * dx + dy * dy < 196) {
                    image.put_pixel((x + dx) as u32, (y + dy) as u32, image::Rgb([255, 90, 60]));
                }
                image
            };
            Reel::looping((0..12).map(frame).collect(), std::time::Duration::from_millis(80)).ok()
        }
        _ => None,
    }
}

pub fn store(chats: usize, messages: usize) -> Result<Store> {
    let mut store = Store::in_memory()?;
    // Nobody in it is real, so it may be shown to anyone.
    store.set("screenshots", "yes")?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as i64;
    let mut jpeg = std::io::Cursor::new(Vec::new());
    hill(96).write_to(&mut jpeg, image::ImageFormat::Jpeg)?;
    let thumb = base64::engine::general_purpose::STANDARD.encode(jpeg.into_inner());
    let mut jpeg = std::io::Cursor::new(Vec::new());
    image::imageops::thumbnail(&streets(), 150, 100).write_to(&mut jpeg, image::ImageFormat::Jpeg)?;
    let map = base64::engine::general_purpose::STANDARD.encode(jpeg.into_inner());
    let mut rooms = serde_json::Map::new();
    let mut events = Vec::new();
    for chat in 0..chats {
        let room = format!("!demo/{chat}");
        let name = NAMES[chat % NAMES.len()];
        let name = if chat < NAMES.len() { name.to_string() } else { format!("{name} {}", chat / NAMES.len() + 1) };
        rooms.insert(room.clone(), json!(name));
        for n in 0..messages {
            let back = (messages - n - 1) as i64 * 37 * 60_000 / (1 + n as i64 % 3) + chat as i64 * 3 * 3_600_000;
            let mine = n % 5 == 1 || n % 5 == 2;
            let film = n == 31 || n == 36;
            let mut content = if n == 33 {
                json!({"msgtype": "m.location", "body": "East ridge car park\nmeet by the gate", "geo_uri": "geo:54.4609,-3.0886", "still.thumbnail": map})
            } else if film {
                json!({"msgtype": "m.video", "body": "clip", "filename": "clip", "info": {"duration": 14000}})
            } else if n % 9 == 7 {
                json!({"msgtype": "m.image", "body": "view from the top", "filename": "photo.jpg"})
            } else if n % 13 == 4 {
                json!({"msgtype": "m.audio", "body": "voice message", "org.matrix.msc3245.voice": {}, "info": {"duration": 14000}})
            } else {
                json!({"msgtype": "m.text", "body": LINES[(n * 7 + chat) % LINES.len()]})
            };
            if n == 36 {
                content["fi.mau.gif"] = json!(true);
            }
            if film || n % 9 == 7 {
                content["still.thumbnail"] = json!(thumb);
            }
            if n % 11 == 5 {
                content["m.relates_to"] = json!({"m.in_reply_to": {"event_id": format!("$demo/{chat}/{}", n - 1)}});
            }
            events.push(json!({
                "type": "m.room.message", "event_id": format!("$demo/{chat}/{n}"), "room_id": room,
                "sender": if mine { "@demo/me".to_string() } else { format!("@demo/{chat}") },
                "still.name": if mine { "me" } else { &name },
                "origin_server_ts": now - back, "content": content
            }));
        }
        events.push(json!({
            "type": "m.reaction", "event_id": format!("$demo/{chat}/like"), "room_id": room, "sender": "@demo/me",
            "origin_server_ts": now - chat as i64 * 3 * 3_600_000,
            "content": {"m.relates_to": {"rel_type": "m.annotation", "event_id": format!("$demo/{chat}/{}", messages - 1), "key": "❤️"}}
        }));
    }
    store.import_bridge(&json!({"me": "@demo/me", "rooms": rooms, "events": events}))?;
    for chat in (0..chats).filter(|chat| chat % 4 != 1) {
        store.mark_seen(&format!("!demo/{chat}"))?;
    }
    Ok(store)
}

/// What the bridge would save after sending this, for trying it without an account.
pub fn echo(message: &serde_json::Value, now: i64) -> serde_json::Value {
    let mut event = json!({"type": "m.room.message", "event_id": format!("$demo/sent/{now}/{}", message["n"]), "room_id": message["chat"],
        "sender": "@demo/me", "still.name": "me", "origin_server_ts": now});
    if message["react"].is_object() {
        event["type"] = json!("m.reaction");
        event["event_id"] = json!(format!("{}/me", message["react"]["id"].as_str().unwrap_or("")));
        event["content"] = json!({"m.relates_to": {"rel_type": "m.annotation", "event_id": message["react"]["id"], "key": message["emoji"]}});
    } else if message["edit"].is_object() {
        event["event_id"] = json!(format!("{}/edit/{}", message["edit"]["id"].as_str().unwrap_or(""), message["n"]));
        event["content"] = json!({
            "msgtype": "m.text", "body": "edit",
            "m.new_content": {"msgtype": "m.text", "body": message["text"]},
            "m.relates_to": {"rel_type": "m.replace", "event_id": message["edit"]["id"]}
        });
    } else if message["delete"].is_object() {
        event["type"] = json!("m.room.redaction");
        event["redacts"] = message["delete"]["id"].clone();
    } else {
        let file = &message["file"];
        event["content"] = match file["image"].as_bool() {
            Some(true) => json!({"msgtype": "m.image", "body": message["text"], "filename": "photo", "still.thumbnail": file["thumb"]}),
            _ if file.is_object() => json!({"msgtype": "m.file", "body": file["name"], "filename": file["name"]}),
            _ => json!({"msgtype": "m.text", "body": message["text"]}),
        };
        if message["reply"].is_object() {
            event["content"]["m.relates_to"] = json!({"m.in_reply_to": {"event_id": message["reply"]["id"]}});
        }
    }
    event
}
