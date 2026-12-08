//! Matrix events become transcript rows.
//!
//! Stable msgtypes come from client-server spec v1.19. Voice markers,
//! galleries, bundled link previews, and view-once are the unstable fields
//! bridges already send. Reading only the stable keys would hide them.

use crate::helper::Spot;
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Notice,
    Photo,
    Video,
    Voice,
    Audio,
    File,
    Sticker,
    Gif,
    Location,
    Gallery,
    Poll,
    Unknown,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Text => "TEXT",
            Kind::Notice => "NOTICE",
            Kind::Photo => "PHOTO",
            Kind::Video => "VIDEO",
            Kind::Voice => "VOICE",
            Kind::Audio => "AUDIO",
            Kind::File => "FILE",
            Kind::Sticker => "STICKER",
            Kind::Gif => "GIF",
            Kind::Location => "LOCATION",
            Kind::Gallery => "GALLERY",
            Kind::Poll => "POLL",
            Kind::Unknown => "UNKNOWN",
        }
    }

    fn carries_bytes(self) -> bool {
        matches!(
            self,
            Kind::Photo
                | Kind::Video
                | Kind::Voice
                | Kind::Audio
                | Kind::File
                | Kind::Sticker
                | Kind::Gif
                | Kind::Gallery
                | Kind::Location
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenGate {
    OnRequest,
    Refused,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bytes {
    None,
    Remote,
    Encrypted,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkCard {
    pub title: String,
    pub site: String,
    pub description: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub event_id: String,
    pub room_id: String,
    pub sender: String,
    pub ts: i64,
    pub kind: Kind,
    pub filename: Option<String>,
    pub caption: Option<String>,
    pub text: Option<String>,
    pub mimetype: Option<String>,
    pub size: Option<u64>,
    pub duration_ms: Option<u64>,
    pub place: Option<String>,
    pub geo_uri: Option<String>,
    /// Where the places in this message are. Only real ones.
    pub places: Vec<Spot>,
    /// Waits for the person, whatever the settings say, because the network is asked as them.
    pub by_click: bool,
    pub prefetch: bool,
    pub open: OpenGate,
    pub waveform_stored: bool,
    pub bytes: Bytes,
    pub reply_to: Option<String>,
    pub gallery_count: Option<usize>,
    pub gallery_first: Option<String>,
    pub poster: bool,
    pub timer: Option<String>,
    pub question: Option<String>,
    pub label: Option<String>,
    pub mxc: Option<String>,
    pub ciphertext_sha256: Option<String>,
    pub reactions: BTreeMap<String, usize>,
    pub links: Vec<LinkCard>,
    /// The name a bridge knows the sender by.
    pub name: Option<String>,
    /// Sent by the linked account. Decided by id, never by display name.
    pub mine: bool,
    /// A small picture that came inside the message. Never set for view-once.
    pub thumb: Option<Vec<u8>>,
    /// Which piece of a bot's answer this is. It changes when the answer does.
    pub newness: i64,
}

impl Item {
    /// Localpart of the Matrix id, which is what the chat shows as a name.
    pub fn speaker(&self) -> String {
        if let Some(name) = &self.name {
            return name.clone();
        }
        let raw = self.sender.trim_start_matches('@');
        let name = raw.split(':').next().unwrap_or(raw);
        if name.is_empty() { "someone".to_string() } else { name.to_string() }
    }

    /// The words a person would read, without the kind tag.
    pub fn blurb(&self) -> String {
        let detail = self
            .caption
            .as_deref()
            .or(self.text.as_deref())
            .or(self.filename.as_deref())
            .or(self.label.as_deref())
            .or(self.place.as_deref())
            .or(self.question.as_deref())
            .unwrap_or("");
        let base = if !detail.is_empty() {
            detail.to_string()
        } else if self.kind == Kind::Voice {
            "voice message".to_string()
        } else {
            self.kind.label().to_ascii_lowercase()
        };
        match (self.duration_ms, self.kind) {
            (Some(ms), Kind::Video | Kind::Voice | Kind::Audio) => format!("{base}  {}s", ms / 1000),
            _ => base,
        }
    }
}

/// `!room:local` is shown as `room`.
pub fn room_title(room_id: &str) -> String {
    let raw = room_id.trim_start_matches('!');
    let name = raw.split(':').next().unwrap_or(raw);
    if name.is_empty() { "room".to_string() } else { name.to_string() }
}

enum Incoming {
    Message(Item),
    Edit { sender: String, target: String, content: Value },
    Reaction { sender: String, target: String, key: String },
    Redaction { target: String },
    Skip,
}

/// `body` is the filename, unless `filename` is set and different, in which
/// case `body` is the caption. Spec v1.10.
pub fn filename_and_caption(body: &str, filename: Option<&str>) -> (String, Option<String>) {
    match filename {
        Some(name) if name != body => (name.to_string(), Some(body.to_string())),
        Some(name) => (name.to_string(), None),
        None => (body.to_string(), None),
    }
}

/// View-once media is never prefetched and never launched. Everything else
/// with bytes launches only after an explicit request.
pub fn launch_allowed(open: OpenGate, asked: bool) -> bool {
    asked && open == OpenGate::OnRequest
}

/// A fixture file is a JSON array of events. A `/sync` body contributes
/// `rooms.join.<room>.timeline.events`, and a missing `room_id` is filled
/// from the join key.
pub fn flatten_events(value: &Value) -> Vec<Value> {
    if let Some(events) = value.as_array() {
        return events.clone();
    }
    let Some(joined) = value
        .pointer("/rooms/join")
        .and_then(Value::as_object)
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (room_id, room) in joined {
        let Some(events) = room.pointer("/timeline/events").and_then(Value::as_array) else {
            continue;
        };
        for event in events {
            let mut event = event.clone();
            if event.get("room_id").and_then(Value::as_str).is_none() {
                event["room_id"] = Value::String(room_id.clone());
            }
            out.push(event);
        }
    }
    out
}

pub fn fold(events: &[Value]) -> Vec<Item> {
    let mut order = Vec::new();
    let mut map: HashMap<String, Item> = HashMap::new();
    let mut reactions = Vec::new();
    let mut seen_reaction = HashSet::new();
    let mut redacted = HashSet::new();

    for event in events {
        match classify(event) {
            Incoming::Message(item) => {
                if map.contains_key(&item.event_id) {
                    continue;
                }
                order.push(item.event_id.clone());
                map.insert(item.event_id.clone(), item);
            }
            Incoming::Edit { sender, target, content } => {
                // Only the author may change a message.
                if let Some(original) = map.get(&target).filter(|item| item.sender == sender).cloned() {
                    map.insert(target, apply_edit(&original, &content));
                }
            }
            Incoming::Reaction { sender, target, key } => {
                if seen_reaction.insert((target.clone(), sender, key.clone())) {
                    reactions.push((target, key));
                }
            }
            Incoming::Redaction { target } => {
                redacted.insert(target);
            }
            Incoming::Skip => {}
        }
    }

    for (target, key) in reactions {
        if redacted.contains(&target) {
            continue;
        }
        if let Some(item) = map.get_mut(&target) {
            *item.reactions.entry(key).or_insert(0) += 1;
        }
    }

    order
        .into_iter()
        .filter(|id| !redacted.contains(id))
        .filter_map(|id| map.remove(&id))
        .collect()
}

fn apply_edit(original: &Item, new_content: &Value) -> Item {
    let event_type = if original.kind == Kind::Sticker {
        "m.sticker"
    } else if original.kind == Kind::Poll {
        "org.matrix.msc3381.poll.start"
    } else {
        "m.room.message"
    };
    let event = serde_json::json!({
        "type": event_type,
        "event_id": original.event_id,
        "room_id": original.room_id,
        "sender": original.sender,
        "origin_server_ts": original.ts,
        "content": new_content,
    });
    let mut updated = match classify(&event) {
        Incoming::Message(item) => item,
        _ => original.clone(),
    };
    updated.event_id = original.event_id.clone();
    updated.room_id = original.room_id.clone();
    updated.sender = original.sender.clone();
    updated.ts = original.ts;
    updated.reply_to = original.reply_to.clone();
    updated.reactions = original.reactions.clone();
    updated.name = original.name.clone();
    updated.newness = original.newness;
    if updated.thumb.is_none() && updated.kind == original.kind && updated.open != OpenGate::Refused {
        updated.thumb = original.thumb.clone();
    }
    updated
}

fn classify(event: &Value) -> Incoming {
    let event_type = event.get("type").and_then(Value::as_str).unwrap_or("");
    let content = event.get("content").cloned().unwrap_or(Value::Null);
    let rel = content.get("m.relates_to");
    let rel_type = rel.and_then(|r| r.get("rel_type")).and_then(Value::as_str);

    if event_type == "m.room.redaction" {
        let target = event
            .get("redacts")
            .or_else(|| content.get("redacts"))
            .and_then(Value::as_str);
        return match target {
            Some(id) => Incoming::Redaction { target: id.to_string() },
            None => Incoming::Skip,
        };
    }

    if event_type == "m.reaction" || rel_type == Some("m.annotation") {
        let sender = event.get("sender").and_then(Value::as_str).unwrap_or("");
        let target = rel.and_then(|r| r.get("event_id")).and_then(Value::as_str);
        let key = rel.and_then(|r| r.get("key")).and_then(Value::as_str);
        return match (target, key) {
            (Some(target), Some(key)) if !sender.is_empty() && !key.is_empty() => {
                Incoming::Reaction {
                    sender: sender.to_string(),
                    target: target.to_string(),
                    key: key.to_string(),
                }
            }
            _ => Incoming::Skip,
        };
    }

    if rel_type == Some("m.replace") {
        let target = rel.and_then(|r| r.get("event_id")).and_then(Value::as_str);
        let new_content = content.get("m.new_content").cloned();
        return match (target, new_content) {
            (Some(target), Some(content)) => Incoming::Edit {
                sender: event.get("sender").and_then(Value::as_str).unwrap_or("@unknown").to_string(),
                target: target.to_string(),
                content,
            },
            _ => Incoming::Skip,
        };
    }

    if !matches!(
        event_type,
        "m.room.message" | "m.sticker" | "org.matrix.msc3381.poll.start"
    ) {
        return Incoming::Skip;
    }

    let Some(event_id) = event.get("event_id").and_then(Value::as_str) else {
        return Incoming::Skip;
    };

    let mut item = item_from_parts(
        event_id,
        event.get("room_id").and_then(Value::as_str).unwrap_or("!unknown"),
        event.get("sender").and_then(Value::as_str).unwrap_or("@unknown"),
        event.get("origin_server_ts").and_then(Value::as_i64).unwrap_or(0),
        event_type,
        &content,
    );
    item.name = event
        .get("still.name")
        .and_then(Value::as_str)
        .map(crate::private::printable)
        .filter(|name| !name.is_empty());
    item.newness = event.get("still.newness").and_then(Value::as_i64).unwrap_or(0);
    Incoming::Message(item)
}

fn item_from_parts(
    event_id: &str,
    room_id: &str,
    sender: &str,
    ts: i64,
    event_type: &str,
    content: &Value,
) -> Item {
    let body = content.get("body").and_then(Value::as_str).unwrap_or("");
    let msgtype = content.get("msgtype").and_then(Value::as_str).unwrap_or("");
    let info = content.get("info");
    let mimetype = info
        .and_then(|i| i.get("mimetype"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let filename_field = content.get("filename").and_then(Value::as_str);
    let (filename, caption) = if uses_caption_rule(event_type, msgtype) {
        let (name, caption) = filename_and_caption(body, filename_field);
        (Some(name), caption)
    } else {
        (filename_field.map(str::to_string), None)
    };

    let kind = kind_of(event_type, msgtype, content, mimetype.as_deref());
    let bytes = bytes_of(content);
    let view_once = content.get("com.beeper.view_limited").is_some_and(|v| !v.is_null());
    let visual = matches!(kind, Kind::Photo | Kind::Video | Kind::Gif | Kind::Sticker | Kind::Gallery);
    let prefetch = visual && !view_once && !matches!(bytes, Bytes::None);
    let open = if !kind.carries_bytes() {
        OpenGate::None
    } else if view_once {
        OpenGate::Refused
    } else {
        OpenGate::OnRequest
    };

    let duration_ms = info
        .and_then(|i| i.get("duration"))
        .and_then(Value::as_u64)
        .or_else(|| {
            content
                .pointer("/org.matrix.msc1767.audio/duration")
                .and_then(Value::as_u64)
        });
    let waveform_stored = content
        .pointer("/org.matrix.msc1767.audio/waveform")
        .and_then(Value::as_array)
        .is_some_and(|samples| !samples.is_empty());

    let (gallery_count, gallery_first) = if kind == Kind::Gallery {
        let items = gallery_items(content);
        let first = items.first().map(|item| {
            let item_body = item.get("body").and_then(Value::as_str).unwrap_or("");
            let item_name = item.get("filename").and_then(Value::as_str);
            filename_and_caption(item_body, item_name).0
        });
        (Some(items.len()), first.filter(|name| !name.is_empty()))
    } else {
        (None, None)
    };

    let links = if kind == Kind::Text || kind == Kind::Notice {
        link_cards(content, body)
    } else {
        Vec::new()
    };

    let text = match kind {
        Kind::Text | Kind::Notice | Kind::Unknown => Some(body.to_string()).filter(|s| !s.is_empty()),
        _ => None,
    };
    let label = if kind == Kind::Sticker {
        Some(body.to_string()).filter(|s| !s.is_empty())
    } else {
        None
    };
    let place = if kind == Kind::Location {
        Some(body.to_string()).filter(|s| !s.is_empty())
    } else {
        None
    };
    let question = if kind == Kind::Poll {
        poll_question(content).or_else(|| Some(body.to_string()).filter(|s| !s.is_empty()))
    } else {
        None
    };

    let filename = match kind {
        Kind::Text | Kind::Notice | Kind::Location | Kind::Poll | Kind::Unknown | Kind::Sticker => None,
        // Element stores the words "Voice message" in body and omits filename.
        Kind::Voice if filename_field.is_none() => None,
        _ => filename.filter(|name| !name.is_empty()),
    };
    let caption = caption.filter(|c| !c.is_empty());

    Item {
        event_id: event_id.to_string(),
        room_id: room_id.to_string(),
        sender: sender.to_string(),
        ts,
        kind,
        filename,
        caption,
        text,
        mimetype,
        size: info.and_then(|i| i.get("size")).and_then(Value::as_u64),
        duration_ms,
        place,
        geo_uri: content.get("geo_uri").and_then(Value::as_str).map(str::to_string),
        by_click: content.get("still.click").and_then(Value::as_bool).unwrap_or(false),
        places: if view_once { Vec::new() } else { places_of(content) },
        prefetch,
        open,
        waveform_stored: kind == Kind::Voice && waveform_stored,
        bytes,
        reply_to: reply_target(content),
        gallery_count,
        gallery_first,
        poster: matches!(kind, Kind::Video | Kind::Gif) && has_thumbnail(content),
        timer: content
            .pointer("/com.beeper.disappearing_timer/type")
            .and_then(Value::as_str)
            .map(str::to_string),
        question,
        label,
        mxc: mxc_of(content),
        ciphertext_sha256: content
            .pointer("/file/hashes/sha256")
            .and_then(Value::as_str)
            .map(str::to_string),
        reactions: BTreeMap::new(),
        links,
        name: None,
        mine: false,
        thumb: content
            .get("still.thumbnail")
            .and_then(Value::as_str)
            .filter(|_| !view_once)
            .and_then(|text| STANDARD.decode(text).ok()),
        newness: 0,
    }
}

/// `geo:51.5,-0.07`, and the same for each place in an AI answer.
fn places_of(content: &Value) -> Vec<Spot> {
    let more = content.get("still.places").and_then(Value::as_array).into_iter().flatten();
    let read = |uri: &Value| {
        let (lat, lon) = uri.as_str()?.strip_prefix("geo:")?.split([';', '?']).next()?.split_once(',')?;
        // A height can follow.
        crate::helper::spot(lat.parse().ok()?, lon.split(',').next()?.parse().ok()?)
    };
    content.get("geo_uri").into_iter().chain(more).filter_map(read).take(30).collect()
}

fn mxc_of(content: &Value) -> Option<String> {
    let direct = content
        .get("url")
        .and_then(Value::as_str)
        .or_else(|| content.pointer("/file/url").and_then(Value::as_str));
    if let Some(uri) = direct.filter(|uri| uri.starts_with("mxc://")) {
        return Some(uri.to_string());
    }
    gallery_items(content).iter().find_map(|item| {
        item.get("url")
            .and_then(Value::as_str)
            .or_else(|| item.pointer("/file/url").and_then(Value::as_str))
            .filter(|uri| uri.starts_with("mxc://"))
            .map(str::to_string)
    })
}

fn uses_caption_rule(event_type: &str, msgtype: &str) -> bool {
    event_type == "m.room.message"
        && matches!(msgtype, "m.image" | "m.video" | "m.audio" | "m.file" | "dm.filament.gallery" | "m.gallery")
}

fn kind_of(event_type: &str, msgtype: &str, content: &Value, mimetype: Option<&str>) -> Kind {
    if event_type == "m.sticker" {
        return Kind::Sticker;
    }
    if event_type == "org.matrix.msc3381.poll.start" {
        return Kind::Poll;
    }
    if msgtype == "dm.filament.gallery" || msgtype == "m.gallery" {
        return Kind::Gallery;
    }
    if content.get("org.matrix.msc3245.voice").is_some() && msgtype == "m.audio" {
        return Kind::Voice;
    }
    if is_gif(msgtype, content, mimetype) {
        return Kind::Gif;
    }
    match msgtype {
        "m.image" => Kind::Photo,
        "m.video" => Kind::Video,
        "m.audio" => Kind::Audio,
        "m.file" => Kind::File,
        "m.location" => Kind::Location,
        "m.text" => Kind::Text,
        "m.notice" => Kind::Notice,
        "m.emote" => Kind::Text,
        "" => Kind::Unknown,
        _ => Kind::Unknown,
    }
}

fn is_gif(msgtype: &str, content: &Value, mimetype: Option<&str>) -> bool {
    let animated = content
        .pointer("/info/is_animated")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let gif_mime = mimetype.is_some_and(|mime| mime.eq_ignore_ascii_case("image/gif"));
    if msgtype == "m.image" && (animated || gif_mime) {
        return true;
    }
    msgtype == "m.video" && (content.get("fi.mau.gif").is_some() || content.get("fi.mau.telegram.gif").is_some())
}

fn bytes_of(content: &Value) -> Bytes {
    if content.get("file").and_then(Value::as_object).is_some() {
        Bytes::Encrypted
    } else if content.get("url").and_then(Value::as_str).is_some() {
        Bytes::Remote
    } else if gallery_items(content).iter().any(|item| {
        item.get("url").and_then(Value::as_str).is_some() || item.get("file").and_then(Value::as_object).is_some()
    }) {
        Bytes::Remote
    } else {
        Bytes::None
    }
}

fn gallery_items(content: &Value) -> Vec<Value> {
    for key in ["items", "itemtypes"] {
        if let Some(items) = content.get(key).and_then(Value::as_array) {
            return items.clone();
        }
    }
    Vec::new()
}

fn has_thumbnail(content: &Value) -> bool {
    let info = content.get("info");
    info.and_then(|i| i.get("thumbnail_url")).and_then(Value::as_str).is_some()
        || info.and_then(|i| i.get("thumbnail_file")).and_then(Value::as_object).is_some()
}

fn reply_target(content: &Value) -> Option<String> {
    let rel = content.get("m.relates_to")?;
    if rel.get("rel_type").and_then(Value::as_str) == Some("m.in_reply_to") {
        if let Some(id) = rel.get("event_id").and_then(Value::as_str) {
            return Some(id.to_string());
        }
    }
    rel.pointer("/m.in_reply_to/event_id")
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn link_cards(content: &Value, body: &str) -> Vec<LinkCard> {
    let Some(previews) = content.get("com.beeper.linkpreviews").and_then(Value::as_array) else {
        return Vec::new();
    };
    previews
        .iter()
        .filter_map(|preview| {
            let matched = preview.get("matched_url").and_then(Value::as_str).unwrap_or("");
            if matched.is_empty() || !body.contains(matched) {
                return None;
            }
            let title = preview.get("og:title").and_then(Value::as_str).unwrap_or("").trim().to_string();
            let description = preview
                .get("og:description")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            if title.is_empty() && description.is_empty() {
                return None;
            }
            let site = preview
                .get("og:site_name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| host_of(matched))
                .unwrap_or_default();
            Some(LinkCard { title, site, description })
        })
        .collect()
}

fn host_of(url: &str) -> Option<String> {
    let rest = url.split("://").nth(1)?;
    let host = rest.split(['/', '?', '#']).next()?.trim();
    if host.is_empty() { None } else { Some(host.to_string()) }
}

fn poll_question(content: &Value) -> Option<String> {
    content
        .pointer("/org.matrix.msc3381.poll.start/question/m.text")
        .or_else(|| content.pointer("/m.poll.start/question/m.text"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn message(id: &str, content: Value) -> Value {
        json!({
            "type": "m.room.message",
            "event_id": id,
            "room_id": "!room:local",
            "sender": "@a:local",
            "origin_server_ts": 1,
            "content": content,
        })
    }

    fn only(events: &[Value]) -> Item {
        let items = fold(events);
        assert_eq!(items.len(), 1, "expected one row, got {items:?}");
        items.into_iter().next().unwrap()
    }

    #[test]
    fn caption_is_body_only_when_filename_differs() {
        let (name, caption) = filename_and_caption("sunset on the roof", Some("IMG_1.jpg"));
        assert_eq!(name, "IMG_1.jpg");
        assert_eq!(caption.as_deref(), Some("sunset on the roof"));

        let (name, caption) = filename_and_caption("beach.jpg", Some("beach.jpg"));
        assert_eq!(name, "beach.jpg");
        assert!(caption.is_none());

        let (name, caption) = filename_and_caption("pier.jpg", None);
        assert_eq!(name, "pier.jpg");
        assert!(caption.is_none());
    }

    #[test]
    fn photo_caption_video_poster_and_file_line() {
        let photo = only(&[message("$p", json!({
            "msgtype": "m.image",
            "body": "sunset on the roof",
            "filename": "IMG_1.jpg",
            "url": "mxc://local/photo",
            "info": {"mimetype": "image/jpeg", "w": 800, "h": 600, "size": 12}
        }))]);
        assert_eq!(photo.kind, Kind::Photo);
        assert_eq!(photo.filename.as_deref(), Some("IMG_1.jpg"));
        assert_eq!(photo.caption.as_deref(), Some("sunset on the roof"));
        assert!(photo.prefetch);
        assert_eq!(photo.open, OpenGate::OnRequest);
        assert!(!launch_allowed(photo.open, false));
        assert!(launch_allowed(photo.open, true));

        let video = only(&[message("$v", json!({
            "msgtype": "m.video",
            "body": "clip.mp4",
            "filename": "clip.mp4",
            "url": "mxc://local/clip",
            "info": {"duration": 15000, "mimetype": "video/mp4", "thumbnail_url": "mxc://local/poster"}
        }))]);
        assert_eq!(video.kind, Kind::Video);
        assert!(video.caption.is_none());
        assert_eq!(video.duration_ms, Some(15000));
        assert!(video.poster);

        let file = only(&[message("$f", json!({
            "msgtype": "m.file",
            "body": "the notes",
            "filename": "notes.pdf",
            "url": "mxc://local/pdf",
            "info": {"mimetype": "application/pdf", "size": 4096}
        }))]);
        assert_eq!(file.kind, Kind::File);
        assert_eq!(file.caption.as_deref(), Some("the notes"));
        assert_eq!(file.size, Some(4096));
        assert!(!file.prefetch);
    }

    #[test]
    fn voice_is_not_a_music_file_and_view_once_refuses_open() {
        let voice = only(&[message("$voice", json!({
            "msgtype": "m.audio",
            "body": "Voice message",
            "url": "mxc://local/voice",
            "info": {"duration": 3200, "mimetype": "audio/ogg", "size": 80},
            "org.matrix.msc3245.voice": {},
            "org.matrix.msc1767.audio": {"duration": 3200, "waveform": [1, 2, 3]},
            "com.beeper.view_limited": {"type": "count", "count": 1}
        }))]);
        assert_eq!(voice.kind, Kind::Voice);
        assert!(voice.waveform_stored);
        assert!(!voice.prefetch);
        assert_eq!(voice.open, OpenGate::Refused);
        assert!(!launch_allowed(voice.open, true));

        let song = only(&[message("$song", json!({
            "msgtype": "m.audio",
            "body": "song.mp3",
            "filename": "song.mp3",
            "url": "mxc://local/song",
            "info": {"duration": 180000, "mimetype": "audio/mpeg"}
        }))]);
        assert_eq!(song.kind, Kind::Audio);
        assert!(!song.waveform_stored);
    }

    #[test]
    fn sticker_without_url_gif_flags_and_gallery_count() {
        let sticker = only(&[json!({
            "type": "m.sticker",
            "event_id": "$stk",
            "room_id": "!room:local",
            "sender": "@a:local",
            "origin_server_ts": 1,
            "content": {
                "body": "cat",
                "info": {"mimetype": "image/webp"},
                "file": {"url": "mxc://local/sticker", "v": "v2"}
            }
        })]);
        assert_eq!(sticker.kind, Kind::Sticker);
        assert_eq!(sticker.bytes, Bytes::Encrypted);
        assert_eq!(sticker.label.as_deref(), Some("cat"));
        assert!(sticker.prefetch);

        let gif = only(&[message("$gif", json!({
            "msgtype": "m.image",
            "body": "party.gif",
            "url": "mxc://local/party",
            "info": {"mimetype": "image/gif", "is_animated": true}
        }))]);
        assert_eq!(gif.kind, Kind::Gif);

        let telegram = only(&[message("$tg", json!({
            "msgtype": "m.video",
            "body": "loop.mp4",
            "filename": "loop.mp4",
            "url": "mxc://local/loop",
            "info": {"mimetype": "video/mp4", "duration": 2000},
            "fi.mau.telegram.gif": {}
        }))]);
        assert_eq!(telegram.kind, Kind::Gif);

        let gallery = only(&[message("$gal", json!({
            "msgtype": "dm.filament.gallery",
            "body": "trip",
            "items": [
                {"msgtype": "m.image", "body": "a.jpg", "url": "mxc://local/a"},
                {"msgtype": "m.image", "body": "b.jpg", "filename": "b.jpg", "url": "mxc://local/b"}
            ]
        }))]);
        assert_eq!(gallery.kind, Kind::Gallery);
        assert_eq!(gallery.gallery_count, Some(2));
        assert_eq!(gallery.gallery_first.as_deref(), Some("a.jpg"));

        let empty = only(&[message("$empty", json!({
            "msgtype": "m.gallery",
            "body": "Gallery"
        }))]);
        assert_eq!(empty.kind, Kind::Gallery);
        assert_eq!(empty.gallery_count, Some(0));
        assert!(!empty.prefetch);
    }

    #[test]
    fn albums_stay_separate_and_links_must_occur_in_the_body() {
        let items = fold(&[
            message("$a", json!({"msgtype": "m.image", "body": "one.jpg", "url": "mxc://local/1"})),
            message("$b", json!({"msgtype": "m.image", "body": "two.jpg", "url": "mxc://local/2"})),
            message("$c", json!({"msgtype": "m.image", "body": "three.jpg", "url": "mxc://local/3"})),
        ]);
        assert_eq!(items.len(), 3);
        assert!(items.iter().all(|item| item.kind == Kind::Photo));

        let linked = only(&[message("$link", json!({
            "msgtype": "m.text",
            "body": "see https://example.com/a",
            "com.beeper.linkpreviews": [{
                "matched_url": "https://example.com/a",
                "og:title": "Example",
                "og:description": "A page",
                "og:site_name": "Example Site"
            }, {
                "matched_url": "https://example.com/a",
                "og:title": "",
                "og:description": ""
            }]
        }))]);
        assert_eq!(linked.links.len(), 1);
        assert_eq!(linked.links[0].title, "Example");

        let dropped = only(&[message("$bad", json!({
            "msgtype": "m.text",
            "body": "nothing to preview",
            "com.beeper.linkpreviews": [{
                "matched_url": "https://evil.example/secret",
                "og:title": "Should Not Show"
            }]
        }))]);
        assert!(dropped.links.is_empty());
    }

    #[test]
    fn edit_keeps_the_reply_redaction_hides_the_line_and_duplicate_reactions_collapse() {
        let events = vec![
            message("$photo", json!({
                "msgtype": "m.image",
                "body": "sunset on the roof",
                "filename": "IMG_1.jpg",
                "url": "mxc://local/photo"
            })),
            message("$reply", json!({
                "msgtype": "m.text",
                "body": "nice",
                "m.relates_to": {"rel_type": "m.in_reply_to", "event_id": "$photo"}
            })),
            json!({
                "type": "m.room.message",
                "event_id": "$edit-reply",
                "sender": "@a:local",
                "room_id": "!room:local",
                "origin_server_ts": 3,
                "content": {
                    "msgtype": "m.text",
                    "body": " * nice photo",
                    "m.new_content": {"msgtype": "m.text", "body": "nice photo"},
                    "m.relates_to": {"rel_type": "m.replace", "event_id": "$reply"}
                }
            }),
            json!({
                "type": "m.room.message",
                "event_id": "$edit-photo",
                "sender": "@a:local",
                "room_id": "!room:local",
                "origin_server_ts": 4,
                "content": {
                    "msgtype": "m.text",
                    "body": " * sunset, later",
                    "m.new_content": {
                        "msgtype": "m.image",
                        "body": "sunset, later",
                        "filename": "IMG_1.jpg",
                        "url": "mxc://local/photo"
                    },
                    "m.relates_to": {"rel_type": "m.replace", "event_id": "$photo"}
                }
            }),
            json!({
                "type": "m.reaction",
                "event_id": "$r1",
                "sender": "@a:local",
                "content": {"m.relates_to": {"rel_type": "m.annotation", "event_id": "$photo", "key": "+1"}}
            }),
            json!({
                "type": "m.reaction",
                "event_id": "$r2",
                "sender": "@a:local",
                "content": {"m.relates_to": {"rel_type": "m.annotation", "event_id": "$photo", "key": "+1"}}
            }),
            json!({
                "type": "m.reaction",
                "event_id": "$r3",
                "sender": "@b:local",
                "content": {"m.relates_to": {"rel_type": "m.annotation", "event_id": "$photo", "key": "+1"}}
            }),
            message("$secret", json!({"msgtype": "m.notice", "body": "secret plan"})),
            json!({
                "type": "m.room.redaction",
                "event_id": "$redact",
                "sender": "@a:local",
                "redacts": "$secret",
                "content": {"reason": "Message disappeared"}
            }),
            json!({
                "type": "m.room.member",
                "event_id": "$join",
                "sender": "@a:local",
                "content": {"membership": "join"}
            }),
        ];
        let items = fold(&events);
        assert!(items.iter().all(|item| item.text.as_deref() != Some("secret plan")));
        assert_eq!(items.len(), 2);
        let photo = items.iter().find(|item| item.event_id == "$photo").unwrap();
        assert_eq!(photo.caption.as_deref(), Some("sunset, later"));
        assert_eq!(photo.reactions.get("+1"), Some(&2));
        let reply = items.iter().find(|item| item.event_id == "$reply").unwrap();
        assert_eq!(reply.text.as_deref(), Some("nice photo"));
        assert_eq!(reply.reply_to.as_deref(), Some("$photo"));
    }

    #[test]
    fn sync_payload_fills_room_id_and_polls_use_the_question() {
        let sync = json!({
            "rooms": {"join": {"!r:local": {"timeline": {"events": [
                {"type": "m.room.message", "event_id": "$s", "sender": "@a:local", "origin_server_ts": 1,
                 "content": {"msgtype": "m.text", "body": "from sync"}},
                {"type": "org.matrix.msc3381.poll.start", "event_id": "$poll", "sender": "@a:local", "origin_server_ts": 2,
                 "content": {"org.matrix.msc3381.poll.start": {"question": {"m.text": "Tea or coffee?"}}}}
            ]}}}}
        });
        let items = fold(&flatten_events(&sync));
        assert_eq!(items[0].room_id, "!r:local");
        assert_eq!(items[0].text.as_deref(), Some("from sync"));
        assert_eq!(items[1].kind, Kind::Poll);
        assert_eq!(items[1].question.as_deref(), Some("Tea or coffee?"));
    }

    #[test]
    fn location_and_timer_are_labels() {
        let place = only(&[message("$loc", json!({
            "msgtype": "m.location",
            "body": "Cafe Rio",
            "geo_uri": "geo:-33.86,151.21"
        }))]);
        assert_eq!(place.kind, Kind::Location);
        assert_eq!(place.place.as_deref(), Some("Cafe Rio"));
        assert_eq!(place.geo_uri.as_deref(), Some("geo:-33.86,151.21"));
        assert_eq!(place.places, [(-33_860_000, 151_210_000)]);
        assert!(!place.prefetch);
        let answer = only(&[message("$m", json!({"msgtype": "m.text", "body": "two", "still.places": ["geo:1,2;u=3", "geo:99,2", "x", "geo:3,4,5"]}))]);
        assert_eq!(answer.places, [(1_000_000, 2_000_000), (3_000_000, 4_000_000)]);

        let timed = only(&[message("$v", json!({
            "msgtype": "m.text",
            "body": "vanish",
            "com.beeper.disappearing_timer": {"type": "after_send", "timer": 60000}
        }))]);
        assert_eq!(timed.timer.as_deref(), Some("after_send"));
    }
}
