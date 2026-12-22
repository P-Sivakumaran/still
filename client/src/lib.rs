//! Terminal transcript for shared Matrix media.
//!
//! Events go in, a still-or-a-label comes out. Opening an original is a
//! separate, explicit decision. A homeserver is addressed only with the
//! authenticated media path from spec v1.11, and a ciphertext is usable
//! only after its SHA-256 matches.

#[macro_use]
pub mod os;
pub mod app;
pub mod brand;
pub mod bridge;
pub mod demo;
pub mod edit;
pub mod files;
pub mod glyphs;
pub mod helper;
pub mod links;
pub mod icons;
pub mod input;
pub mod login;
pub mod media;
pub mod parse;
pub mod people;
pub mod place;
pub mod present;
pub mod preview;
pub mod private;
pub mod protocol;
pub mod reel;
pub mod shelf;
pub mod store;
pub mod theme;
pub mod thumbs;
pub mod ui;
pub mod voice;
pub mod whatsapp;
pub mod window;

#[cfg(any(target_os = "macos", target_os = "windows"))]
mod shelf_host;
#[cfg(any(target_os = "macos", target_os = "windows"))]
pub mod app_window;

pub use parse::{fold, flatten_events, Item, Kind};
pub use present::render;
pub use protocol::image_protocol;
