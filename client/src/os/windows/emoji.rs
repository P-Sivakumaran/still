//! Emoji in color, from the font Windows has for them.

use crate::os::Emoji;
use windows::core::w;
use windows::Win32::Graphics::Direct2D::Common::{D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_POINT_2F};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::{CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory, WICBitmapCacheOnLoad};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};

const SIDE: u32 = 16;
/// The font's emoji are about a third wider than this.
const SIZE: f32 = 11.6;

pub fn draw_emoji(symbol: &str) -> Option<Emoji> {
    draw(symbol).ok().filter(|pixels| pixels.iter().any(|pixel| pixel[3] > 0))
}

fn draw(symbol: &str) -> windows::core::Result<Emoji> {
    let text: Vec<u16> = symbol.encode_utf16().collect();
    let side = SIDE as f32;
    let mut bytes = [0u8; (SIDE * SIDE * 4) as usize];
    // SAFETY: every object is used on the thread that made it, and `bytes` holds the whole picture.
    unsafe {
        // The same kind the window uses. It is fine if this thread has it already.
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let pictures: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let bitmap = pictures.CreateBitmap(SIDE, SIDE, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)?;
        let shapes: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        let look = D2D1_RENDER_TARGET_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        let target = shapes.CreateWicBitmapRenderTarget(&bitmap, &look)?;
        let letters: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
        let format =
            letters.CreateTextFormat(w!("Segoe UI Emoji"), None, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, SIZE, w!("en-us"))?;
        format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
        format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        let layout = letters.CreateTextLayout(&text, &format, side, side)?;
        // For the few that have no color.
        let brush = target.CreateSolidColorBrush(&D2D1_COLOR_F { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }, None)?;
        target.BeginDraw();
        target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        target.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
        target.DrawTextLayout(D2D_POINT_2F { x: 0.0, y: 0.0 }, &layout, &brush, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
        target.EndDraw(None, None)?;
        bitmap.CopyPixels(std::ptr::null(), SIDE * 4, &mut bytes)?;
    }
    let mut pixels: Emoji = [[0; 4]; 256];
    for (pixel, [b, g, r, cover]) in pixels.iter_mut().zip(bytes.as_chunks::<4>().0) {
        *pixel = [*r, *g, *b, *cover];
    }
    Ok(pixels)
}
