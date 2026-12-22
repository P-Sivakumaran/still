//! Gives the Windows programs their icon, and the name that Task Manager shows. The Mac app gets
//! both from its bundle.

use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=icon/still.ico");
    let target = |name: &str| std::env::var(format!("CARGO_CFG_TARGET_{name}")).unwrap_or_default();
    if target("OS") != "windows" || target("ENV") != "msvc" {
        return;
    }
    let out = Path::new(&std::env::var("OUT_DIR").expect("cargo sets it")).join("still.res");
    let icon = std::fs::read("icon/still.ico").expect("read the icon");
    std::fs::write(&out, resources(&icon)).expect("write the resources");
    println!("cargo:rustc-link-arg-bins={}", out.display());
}

/// A file the linker takes as it is: an empty entry, each picture, the list of them, and the version.
fn resources(icon: &[u8]) -> Vec<u8> {
    let word = |at: usize| u16::from_le_bytes([icon[at], icon[at + 1]]);
    let long = |at: usize| u32::from_le_bytes([icon[at], icon[at + 1], icon[at + 2], icon[at + 3]]) as usize;
    let mut out = entry(0, 0, &[]);
    let count = word(4);
    let mut list = icon[..6].to_vec();
    for n in 0..count {
        let at = 6 + usize::from(n) * 16;
        out.extend(entry(3, n + 1, &icon[long(at + 12)..long(at + 12) + long(at + 8)]));
        // The same line, with the picture's number where the file has its place.
        list.extend(&icon[at..at + 12]);
        list.extend((n + 1).to_le_bytes());
    }
    out.extend(entry(14, 1, &list));
    out.extend(entry(16, 1, &version()));
    out
}

fn entry(kind: u16, name: u16, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(32u32.to_le_bytes());
    for id in [0xffff, kind, 0xffff, name] {
        out.extend(id.to_le_bytes());
    }
    out.extend([0; 4]);
    // Neutral flags, and English.
    let (flags, language): (u16, u16) = if kind == 0 { (0, 0) } else { (0x1030, 0x0409) };
    out.extend([flags.to_le_bytes(), language.to_le_bytes()].concat());
    out.extend([0; 8]);
    out.extend(data);
    pad(&mut out);
    out
}

fn pad(out: &mut Vec<u8>) {
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}

fn version() -> Vec<u8> {
    let text = std::env::var("CARGO_PKG_VERSION").expect("cargo sets it");
    let mut parts = text.split(['.', '-']).map(|part| part.parse::<u16>().unwrap_or(0));
    let [major, minor, patch] = [(); 3].map(|()| parts.next().unwrap_or(0));
    let number = [minor.to_le_bytes(), major.to_le_bytes(), 0u16.to_le_bytes(), patch.to_le_bytes()].concat();
    let mut fixed = [0xfeef_04bdu32, 0x0001_0000].map(u32::to_le_bytes).concat();
    fixed.extend(&number);
    fixed.extend(&number);
    // Flags, then "for Windows" and "a program".
    fixed.extend([0x3f, 0, 0x0004_0004, 1, 0, 0, 0u32].map(u32::to_le_bytes).concat());
    let words = [("CompanyName", "still"), ("FileDescription", "still"), ("FileVersion", &text), ("ProductName", "still"), ("ProductVersion", &text)];
    let words: Vec<Vec<u8>> = words.iter().map(|(name, value)| block(name, true, &wide(value), &[])).collect();
    let table = block("StringFileInfo", true, &[], &[block("040904b0", true, &[], &words)]);
    let language = block("VarFileInfo", true, &[], &[block("Translation", false, &[0x09, 0x04, 0xb0, 0x04], &[])]);
    block("VS_VERSION_INFO", false, &fixed, &[table, language])
}

fn wide(text: &str) -> Vec<u8> {
    text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

/// One part of a version: its length, its value's length, its kind, its name, its value, and what is in it.
fn block(name: &str, text: bool, value: &[u8], inner: &[Vec<u8>]) -> Vec<u8> {
    let mut out = vec![0; 2];
    // Text is counted in letters.
    let long = if text { value.len() / 2 } else { value.len() };
    out.extend((long as u16).to_le_bytes());
    out.extend(u16::from(text).to_le_bytes());
    out.extend(wide(name));
    pad(&mut out);
    out.extend(value);
    for part in inner {
        pad(&mut out);
        out.extend(part);
    }
    let whole = out.len() as u16;
    out[..2].copy_from_slice(&whole.to_le_bytes());
    out
}
