//! One stable text line per shared message, plus link and reaction lines.

use crate::parse::{Bytes, Item, Kind, OpenGate};
use std::collections::BTreeMap;

pub fn render(items: &[Item], protocol: &str) -> String {
    let mut out = format!("PROTOCOL\t{}\n", sanitize(protocol));
    for item in items {
        out.push_str(&main_line(item));
        out.push('\n');
        for link in &item.links {
            out.push_str(&link_line(&item.event_id, &link.title, &link.site, &link.description));
            out.push('\n');
        }
        for (key, count) in &item.reactions {
            out.push_str(&format!(
                "{id}\tREACT\tkey={key}\tcount={count}\n",
                id = sanitize(&item.event_id),
                key = sanitize(key),
            ));
        }
    }
    out
}

fn main_line(item: &Item) -> String {
    let mut fields = BTreeMap::new();
    fields.insert("sender", item.sender.clone());
    insert(&mut fields, "file", item.filename.as_deref());
    insert(&mut fields, "caption", item.caption.as_deref());
    insert(&mut fields, "body", item.text.as_deref());
    insert(&mut fields, "label", item.label.as_deref());
    insert(&mut fields, "mime", item.mimetype.as_deref());
    if let Some(size) = item.size {
        fields.insert("size", size.to_string());
    }
    if let Some(duration) = item.duration_ms {
        fields.insert("duration_ms", duration.to_string());
    }
    insert(&mut fields, "place", item.place.as_deref());
    insert(&mut fields, "geo", item.geo_uri.as_deref());
    insert(&mut fields, "reply_to", item.reply_to.as_deref());
    insert(&mut fields, "timer", item.timer.as_deref());
    insert(&mut fields, "question", item.question.as_deref());
    insert(&mut fields, "mxc", item.mxc.as_deref());
    if item.kind.carries_policy() {
        fields.insert("prefetch", yes_no(item.prefetch));
        fields.insert("open", open_label(item.open));
        fields.insert("bytes", bytes_label(item.bytes));
    }
    if item.kind == Kind::Voice {
        fields.insert("waveform", if item.waveform_stored { "stored" } else { "absent" }.to_string());
        fields.insert("bars", "no".to_string());
    }
    if item.kind == Kind::Video {
        fields.insert("poster", yes_no(item.poster));
    }
    if item.kind == Kind::Gallery {
        if let Some(count) = item.gallery_count {
            fields.insert("count", count.to_string());
        }
        insert(&mut fields, "first", item.gallery_first.as_deref());
    }
    let mut line = format!("{}\t{}", sanitize(&item.event_id), item.kind.label());
    for (key, value) in fields {
        line.push('\t');
        line.push_str(key);
        line.push('=');
        line.push_str(&sanitize(&value));
    }
    line
}

fn link_line(event_id: &str, title: &str, site: &str, description: &str) -> String {
    let mut fields = BTreeMap::new();
    if !title.is_empty() {
        fields.insert("title", title.to_string());
    }
    if !site.is_empty() {
        fields.insert("site", site.to_string());
    }
    if !description.is_empty() {
        fields.insert("description", description.to_string());
    }
    let mut line = format!("{}\tLINK", sanitize(event_id));
    for (key, value) in fields {
        line.push('\t');
        line.push_str(key);
        line.push('=');
        line.push_str(&sanitize(&value));
    }
    line
}

fn insert(fields: &mut BTreeMap<&'static str, String>, key: &'static str, value: Option<&str>) {
    if let Some(value) = value.filter(|value| !value.is_empty()) {
        fields.insert(key, value.to_string());
    }
}

fn yes_no(value: bool) -> String {
    if value { "yes" } else { "no" }.to_string()
}

fn open_label(open: OpenGate) -> String {
    match open {
        OpenGate::OnRequest => "on-request",
        OpenGate::Refused => "refused",
        OpenGate::None => "none",
    }
    .to_string()
}

fn bytes_label(bytes: Bytes) -> String {
    match bytes {
        Bytes::Remote => "remote",
        Bytes::Encrypted => "encrypted",
        Bytes::None => "none",
    }
    .to_string()
}

fn sanitize(value: &str) -> String {
    crate::private::printable(&value.replace(['\t', '\n', '\r'], " "))
}

trait PolicyKind {
    fn carries_policy(self) -> bool;
}

impl PolicyKind for Kind {
    fn carries_policy(self) -> bool {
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
