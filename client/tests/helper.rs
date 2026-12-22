//! The helper is still itself, so these need the built program.
#![cfg(any(target_os = "macos", target_os = "windows"))]

use still_chat::helper;

/// Two pages, 200 by 100 points. The left half of the second is red.
fn pdf() -> Vec<u8> {
    let page = |n: u8| format!("<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 100]/Contents {n} 0 R/Resources<</Font<</F<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>>>>>>>");
    let stream = |text: &str| format!("<</Length {}>>stream\n{text}\nendstream", text.len());
    let parts = [
        "<</Type/Catalog/Pages 2 0 R>>".to_string(),
        "<</Type/Pages/Kids[3 0 R 4 0 R]/Count 2>>".to_string(),
        page(5),
        page(6),
        stream("BT /F 40 Tf 10 30 Td (Hello) Tj ET"),
        stream("1 0 0 rg 0 0 100 100 re f"),
    ];
    let mut out = "%PDF-1.4\n".to_string();
    let mut at = Vec::new();
    for (n, part) in parts.iter().enumerate() {
        at.push(out.len());
        out += &format!("{} 0 obj{part}endobj\n", n + 1);
    }
    let table = out.len();
    out += "xref\n0 7\n0000000000 65535 f \n";
    out += &at.iter().map(|at| format!("{at:010} 00000 n \n")).collect::<String>();
    out += &format!("trailer<</Size 7/Root 1 0 R>>\nstartxref\n{table}\n%%EOF");
    out.into_bytes()
}

#[test]
fn a_pdf_page_is_drawn_inside_the_sandbox() {
    let exe = std::path::Path::new(env!("CARGO_BIN_EXE_still"));
    let (words, pages) = helper::page_by(exe, &pdf(), 1).unwrap();
    assert_eq!((pages, words.dimensions()), (2, (1600, 800)));
    assert!(words.pixels().any(|pixel| pixel.0[0] < 60), "the words are there");
    let (half, _) = helper::page_by(exe, &pdf(), 2).unwrap();
    assert!(half.get_pixel(400, 400).0[1] < 80 && half.get_pixel(1200, 400).0 == [255; 3]);
    assert!(helper::page_by(exe, &pdf(), 3).is_err());
    assert!(helper::page_by(exe, b"%PDF-nonsense", 1).is_err());
}

/// Apple's maps need no test of ours. This one asks OpenStreetMap, so it runs only when it is named.
#[cfg(target_os = "windows")]
#[test]
#[ignore = "asks OpenStreetMap"]
fn a_map_comes_through_the_sandbox() {
    let exe = std::path::Path::new(env!("CARGO_BIN_EXE_still"));
    let spots = [helper::spot(-35.3081, 149.1244).unwrap(), helper::spot(-35.2938, 149.1392).unwrap()];
    let view = helper::View::around(&spots).unwrap();
    let map = helper::map_by(exe, view, &spots, [255, 200, 80], [16, 14, 10]).unwrap();
    assert!(map.width() > 700 && map.height() > 450, "{:?}", map.dimensions());
    let again = std::time::Instant::now();
    let same = helper::map_by(exe, view, &spots, [255, 200, 80], [16, 14, 10]).unwrap();
    assert_eq!(map, same);
    println!("the second time took {:?}", again.elapsed());
    if let Ok(folder) = std::env::var("STILL_PICTURES") {
        map.save(format!("{folder}/map.png")).unwrap();
    }
}
