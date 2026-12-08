//! Bridge supervision and `com.beeper.room_features`.
//!
//! The event type and the support levels come from `mautrix/go` `event/capabilities.go`
//! on `main`: `-2` rejected, `-1` dropped, `0` unsupported, `1` partial, `2` full.
//! A file capability is keyed by msgtype (`m.image`, `org.matrix.msc3245.voice`,
//! `fi.mau.gif`, `m.sticker`). A send proceeds only when the level is partial or full.

use anyhow::{Context, Result};
use serde_json::Value;
use std::path::Path;
use std::process::Command;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendDecision {
    Allow,
    Refuse(&'static str),
}

pub fn process_up(program: &Path) -> Result<bool> {
    let status = Command::new(program)
        .status()
        .with_context(|| format!("run {}", program.display()))?;
    Ok(status.success())
}

pub fn with_bridge_gap(transcript: &str, down: bool) -> String {
    if !down {
        return transcript.to_string();
    }
    match transcript.find('\n') {
        Some(pos) => {
            let mut out = String::with_capacity(transcript.len() + 32);
            out.push_str(&transcript[..=pos]);
            out.push_str("bridge\tGAP\tprocess=down\n");
            out.push_str(&transcript[pos + 1..]);
            out
        }
        None => format!("{transcript}\nbridge\tGAP\tprocess=down\n"),
    }
}

/// `features` is the content object of `com.beeper.room_features`. Missing
/// features means the room has not been read yet, so nothing is sent.
pub fn decide(features: Option<&str>, kind: &str, mime: Option<&str>) -> SendDecision {
    let Some(text) = features.map(str::trim).filter(|value| !value.is_empty()) else {
        return SendDecision::Refuse("features-missing");
    };
    let Ok(content) = serde_json::from_str::<Value>(text) else {
        return SendDecision::Refuse("features-missing");
    };
    if kind == "text" {
        return SendDecision::Allow;
    }
    let level = match kind {
        "image" => file_level(&content, "m.image", mime),
        "video" => file_level(&content, "m.video", mime),
        "audio" => file_level(&content, "m.audio", mime),
        "file" => file_level(&content, "m.file", mime),
        "voice" => file_level(&content, "org.matrix.msc3245.voice", mime),
        "gif" => file_level(&content, "fi.mau.gif", mime),
        "sticker" => file_level(&content, "m.sticker", mime),
        "location" => scalar_level(&content, "location_message"),
        "poll" => scalar_level(&content, "poll"),
        "reply" => scalar_level(&content, "reply"),
        "reaction" => scalar_level(&content, "reaction"),
        _ => return SendDecision::Refuse("unsupported"),
    };
    match level {
        Some(SendDecision::Allow) => SendDecision::Allow,
        Some(decision) => decision,
        None => SendDecision::Refuse("unsupported"),
    }
}

fn file_level(content: &Value, key: &str, mime: Option<&str>) -> Option<SendDecision> {
    let entry = content.get("file")?.get(key)?;
    let Some(mime) = mime.filter(|value| !value.is_empty()) else {
        return Some(SendDecision::Refuse("mime"));
    };
    Some(from_level(entry.get("mime_types")?.get(mime)?.as_i64()))
}

fn scalar_level(content: &Value, key: &str) -> Option<SendDecision> {
    Some(from_level(content.get(key).and_then(Value::as_i64)))
}

fn from_level(level: Option<i64>) -> SendDecision {
    match level {
        Some(n) if n >= 1 => SendDecision::Allow,
        Some(n) if n <= -2 => SendDecision::Refuse("rejected"),
        Some(-1) => SendDecision::Refuse("dropped"),
        _ => SendDecision::Refuse("unsupported"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FEATURES: &str = r#"{
        "id": "whatsapp",
        "reply": 2,
        "reaction": 1,
        "location_message": -2,
        "poll": 0,
        "file": {
            "m.image": {"mime_types": {"image/jpeg": 2}},
            "org.matrix.msc3245.voice": {"mime_types": {"audio/ogg": -2}},
            "m.video": {"mime_types": {"video/mp4": -1}}
        }
    }"#;

    #[test]
    fn partial_and_full_may_send_and_the_rest_may_not() {
        assert_eq!(decide(None, "image", Some("image/jpeg")), SendDecision::Refuse("features-missing"));
        assert_eq!(decide(Some(FEATURES), "text", None), SendDecision::Allow);
        assert_eq!(decide(Some(FEATURES), "image", Some("image/jpeg")), SendDecision::Allow);
        assert_eq!(decide(Some(FEATURES), "image", Some("image/png")), SendDecision::Refuse("unsupported"));
        assert_eq!(decide(Some(FEATURES), "image", None), SendDecision::Refuse("mime"));
        assert_eq!(decide(Some(FEATURES), "voice", Some("audio/ogg")), SendDecision::Refuse("rejected"));
        assert_eq!(decide(Some(FEATURES), "video", Some("video/mp4")), SendDecision::Refuse("dropped"));
        assert_eq!(decide(Some(FEATURES), "location", None), SendDecision::Refuse("rejected"));
        assert_eq!(decide(Some(FEATURES), "poll", None), SendDecision::Refuse("unsupported"));
        assert_eq!(decide(Some(FEATURES), "reply", None), SendDecision::Allow);
        assert_eq!(decide(Some(FEATURES), "reaction", None), SendDecision::Allow);
        let transcript = "PROTOCOL\thalfblocks\n$photo\tPHOTO\n";
        assert_eq!(with_bridge_gap(transcript, false), transcript);
        assert!(with_bridge_gap(transcript, true).contains("bridge\tGAP\tprocess=down\n"));
    }
}
