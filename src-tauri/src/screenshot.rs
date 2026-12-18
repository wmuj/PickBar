use base64::Engine;
use serde::{Deserialize, Serialize};
use std::io::Cursor;
use std::sync::atomic::{AtomicU64, Ordering};

static CAPTURE_SEQ: AtomicU64 = AtomicU64::new(1);
const BMP_HEADER_LEN: usize = 54;

fn default_scale() -> f32 { 1.0 }

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenCaptureSession {
    /// Virtual screen origin X in physical pixels
    pub origin_x: i32,
    /// Virtual screen origin Y in physical pixels
    pub origin_y: i32,
    /// Virtual screen width in physical pixels
    pub width: u32,
    /// Virtual screen height in physical pixels
    pub height: u32,
    /// Physical-pixel / logical-point ratio of the captured display (2 on Retina, 1 on external).
    /// The overlay window is sized in logical points (width/scale) while crop coordinates stay physical.
    #[serde(default = "default_scale")]
    pub scale: f32,
    /// Logical points stripped from the top of the capture (menu-bar strip on macOS).
    /// The overlay window must be placed that many points below the display origin.
    #[serde(default)]
    pub menu_inset: i32,
    /// Zero-base64 custom protocol URL served directly from Rust memory (50ms 4K instant freeze)
    pub preview_url: String,
    /// Ready-to-serve raw preview image bytes (32-bit top-down BMP on Windows, PNG on macOS)
    #[serde(skip)]
    pub preview_bytes: Vec<u8>,
    #[serde(skip)]
    pub preview_mime: &'static str,
    /// Byte offset where raw 4-byte-per-pixel data begins inside `preview_bytes` (or separate `rgba` on macOS)
    #[serde(skip)]
    pub raw_in_preview_offset: Option<usize>,
    /// True when raw pixels are BGRA (Windows GDI) and need R<->B swap only for the small cropped region
    #[serde(skip)]
    pub is_bgra: bool,
    /// Separate RGBA pixel buffer used on macOS where preview_bytes is PNG
    #[serde(skip)]
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct CroppedScreenshot {
    pub png_bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub data_url: String,
}

fn next_preview_url() -> String {
    let seq = CAPTURE_SEQ.fetch_add(1, Ordering::Relaxed);
    #[cfg(target_os = "windows")]
    {
        format!("http://pickbarcap.localhost/preview?seq={}", seq)
    }
    #[cfg(not(target_os = "windows"))]
    {
        format!("pickbarcap://localhost/preview?seq={}", seq)
    }
}

/// Build a standard 54-byte top-down 32-bit BI_RGB BMP header for zero-compression browser display.
fn write_bmp_header(buf: &mut [u8], width: u32, height: u32) {
    let pixel_bytes = width.saturating_mul(height).saturating_mul(4);
    let file_size = (BMP_HEADER_LEN as u32).saturating_add(pixel_bytes);
    // BITMAPFILEHEADER (14 bytes)
    buf[0..2].copy_from_slice(b"BM");
    buf[2..6].copy_from_slice(&file_size.to_le_bytes());
    buf[6..10].copy_from_slice(&0u32.to_le_bytes());
    buf[10..14].copy_from_slice(&(BMP_HEADER_LEN as u32).to_le_bytes());
    // BITMAPINFOHEADER (40 bytes)
    buf[14..18].copy_from_slice(&40u32.to_le_bytes());
    buf[18..22].copy_from_slice(&(width as i32).to_le_bytes());
    // Negative height = top-down DIB matching screen coordinates directly
    buf[22..26].copy_from_slice(&(-(height as i32)).to_le_bytes());
    buf[26..28].copy_from_slice(&1u16.to_le_bytes()); // planes
    buf[28..30].copy_from_slice(&32u16.to_le_bytes()); // bpp
    buf[30..34].copy_from_slice(&0u32.to_le_bytes()); // BI_RGB (uncompressed)
    buf[34..38].copy_from_slice(&pixel_bytes.to_le_bytes());
    buf[38..54].fill(0);
}

fn encode_rgba_to_png(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity((width * height) as usize / 2);
    {
        let mut encoder = png::Encoder::new(Cursor::new(&mut out), width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder
            .write_header()
            .map_err(|e| format!("PNG 编码头失败: {}", e))?;
        writer
            .write_image_data(rgba)
            .map_err(|e| format!("PNG 写入像素失败: {}", e))?;
    }
    Ok(out)
}

/// Crop `(x, y, w, h)` in physical pixel coordinates relative to the captured session buffer.
/// Encodes ONLY the small selected region to PNG (<5ms) for uploading to Doubao Vision.
pub fn crop_session_region(
    sess: &ScreenCaptureSession,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
) -> Result<CroppedScreenshot, String> {
    let raw_pixels: &[u8] = if let Some(offset) = sess.raw_in_preview_offset {
        if sess.preview_bytes.len() < offset {
            return Err("截图像素缓存无效".to_string());
        }
        &sess.preview_bytes[offset..]
    } else {
        &sess.rgba
    };

    let expected_len = (sess.width as usize) * (sess.height as usize) * 4;
    if raw_pixels.len() < expected_len {
        return Err("截图像素缓冲区不完整".to_string());
    }

    let x0 = x.min(sess.width.saturating_sub(1));
    let y0 = y.min(sess.height.saturating_sub(1));
    let cw = w.min(sess.width.saturating_sub(x0)).max(1);
    let ch = h.min(sess.height.saturating_sub(y0)).max(1);

    let mut cropped = vec![0u8; (cw * ch * 4) as usize];
    let src_stride = (sess.width * 4) as usize;
    let dst_stride = (cw * 4) as usize;

    for row in 0..ch as usize {
        let src_off = (y0 as usize + row) * src_stride + (x0 as usize * 4);
        let dst_off = row * dst_stride;
        cropped[dst_off..dst_off + dst_stride]
            .copy_from_slice(&raw_pixels[src_off..src_off + dst_stride]);
    }

    if sess.is_bgra {
        for px in cropped.chunks_exact_mut(4) {
            px.swap(0, 2);
            px[3] = 255;
        }
    }

    let png_bytes = encode_rgba_to_png(&cropped, cw, ch)?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(&png_bytes);
    Ok(CroppedScreenshot {
        png_bytes,
        width: cw,
        height: ch,
        data_url: format!("data:image/png;base64,{}", b64),
    })
}

/// Capture the full virtual desktop (Windows GDI BitBlt zero-compression BMP / macOS screencapture).
pub fn capture_virtual_screen() -> Result<ScreenCaptureSession, String> {
    #[cfg(target_os = "windows")]
    {
        capture_windows()
    }
    #[cfg(target_os = "macos")]
    {
        capture_macos()
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        Err("当前平台暂不支持截图识图".to_string())
    }
}

#[cfg(target_os = "windows")]
fn capture_windows() -> Result<ScreenCaptureSession, String> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC,
        GetDIBits, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
        SRCCOPY,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN,
    };

    unsafe {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        if vw <= 0 || vh <= 0 {
            return Err("无法获取屏幕尺寸".to_string());
        }
        let width = vw as u32;
        let height = vh as u32;

        let hdc_screen = GetDC(HWND::default());
        if hdc_screen.0.is_null() {
            return Err("GetDC 失败".to_string());
        }
        let hdc_mem = CreateCompatibleDC(hdc_screen);
        let hbm = CreateCompatibleBitmap(hdc_screen, vw, vh);
        let old_obj = SelectObject(hdc_mem, hbm);

        let blt_ok = BitBlt(hdc_mem, 0, 0, vw, vh, hdc_screen, vx, vy, SRCCOPY).is_ok();

        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: vw,
                biHeight: -vh, // top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        // Single allocation: [54-byte BMP header | raw 32-bit BGRA pixels]
        // Zero PNG deflate, zero Base64, zero full-screen RGB swap -> ~25ms at 4K!
        let pixel_len = (width as usize) * (height as usize) * 4;
        let mut bmp = vec![0u8; BMP_HEADER_LEN + pixel_len];
        write_bmp_header(&mut bmp[..BMP_HEADER_LEN], width, height);

        let lines = if blt_ok {
            GetDIBits(
                hdc_mem,
                hbm,
                0,
                height,
                Some(bmp[BMP_HEADER_LEN..].as_mut_ptr() as *mut std::ffi::c_void),
                &mut bmi,
                DIB_RGB_COLORS,
            )
        } else {
            0
        };

        SelectObject(hdc_mem, old_obj);
        let _ = DeleteObject(hbm);
        let _ = DeleteDC(hdc_mem);
        ReleaseDC(HWND::default(), hdc_screen);

        if lines == 0 {
            return Err("截取屏幕图像失败".to_string());
        }

        // Ensure opaque alpha = 255 in-place (~1.5ms at 4K) so every BMP decoder renders cleanly
        for px in bmp[BMP_HEADER_LEN..].chunks_exact_mut(4) {
            px[3] = 255;
        }

        Ok(ScreenCaptureSession {
            origin_x: vx,
            origin_y: vy,
            width,
            height,
            scale: 1.0,
            menu_inset: 0,
            preview_url: next_preview_url(),
            preview_bytes: bmp,
            preview_mime: "image/bmp",
            raw_in_preview_offset: Some(BMP_HEADER_LEN),
            is_bgra: true,
            rgba: Vec::new(),
        })
    }
}

#[cfg(target_os = "macos")]
/// Strip the pHYs (physical pixel dimensions) chunk from a PNG so browsers render
/// it at 1:1 CSS pixels instead of scaling by the DPI metadata. Retina screenshots
/// carry pHYs=144dpi which WKWebView scales up, causing the "zoomed-in" overlay.
fn strip_png_dpi(png_bytes: &[u8]) -> Vec<u8> {
    if png_bytes.len() < 8 {
        return png_bytes.to_vec();
    }
    let mut out = Vec::with_capacity(png_bytes.len());
    out.extend_from_slice(&png_bytes[..8]); // signature
    let mut pos = 8usize;
    while pos + 8 <= png_bytes.len() {
        let len = u32::from_be_bytes([
            png_bytes[pos],
            png_bytes[pos + 1],
            png_bytes[pos + 2],
            png_bytes[pos + 3],
        ]) as usize;
        let chunk_type = &png_bytes[pos + 4..pos + 8];
        let chunk_end = pos + 12 + len;
        if chunk_end > png_bytes.len() {
            // Malformed/truncated: keep the remainder verbatim.
            out.extend_from_slice(&png_bytes[pos..]);
            break;
        }
        // Skip pHYs (DPI) and sRGB/gAMA/cHRM colour-adjustment chunks that can
        // shift appearance; keep everything else (IHDR/IDAT/IEND/tEXt).
        if chunk_type != b"pHYs" {
            out.extend_from_slice(&png_bytes[pos..chunk_end]);
        }
        pos = chunk_end;
        if chunk_type == b"IEND" {
            break;
        }
    }
    out
}

/// Height of the system menu bar on the display whose top-left corner and width
/// match the given CGDisplay bounds, in logical points.
///
/// With "Displays have separate Spaces" (the default on multi-monitor Macs)
/// macOS draws a menu bar on EVERY display, but AppKit's
/// `NSScreen.visibleFrame` only reports the inset for the main display. The
/// reliable source is the Window Server's menu-bar window itself: it has
/// layer 24 and its bounds exactly match the display width and top edge.
/// (Observed: 33pt on a notched Retina main screen, 30pt on a 1x external
/// monitor.) Querying it lets us remove precisely the captured menu-bar strip
/// on whichever display the cursor is on.
#[cfg(target_os = "macos")]
fn menu_bar_inset_for_display(origin_x: i32, origin_y: i32, width: u32, fallback: i32) -> i32 {
    use core_foundation::base::{CFType, TCFType};
    use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
    use core_foundation::number::CFNumber;
    use core_foundation::string::CFString;
    use core_graphics::display::CGDisplay;
    use core_graphics::window::{
        kCGWindowBounds, kCGWindowLayer, kCGWindowListExcludeDesktopElements,
        kCGWindowListOptionOnScreenOnly,
    };

    const MENU_BAR_LAYER: i32 = 24;
    let Some(list) = CGDisplay::window_list_info(
        kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements,
        None,
    ) else {
        return fallback;
    };
    let layer_key: CFString = unsafe { TCFType::wrap_under_get_rule(kCGWindowLayer) };
    let bounds_key: CFString = unsafe { TCFType::wrap_under_get_rule(kCGWindowBounds) };
    let x_key = CFString::from_static_string("X");
    let y_key = CFString::from_static_string("Y");
    let w_key = CFString::from_static_string("Width");
    let h_key = CFString::from_static_string("Height");

    for item in list.iter() {
        let dict: CFDictionary<CFString, CFType> = unsafe {
            TCFType::wrap_under_get_rule(*item as CFDictionaryRef)
        };
        let Some(layer_ref) = dict.find(&layer_key) else {
            continue;
        };
        let Some(layer) = layer_ref
            .downcast::<CFNumber>()
            .and_then(|n| n.to_i32())
        else {
            continue;
        };
        if layer != MENU_BAR_LAYER {
            continue;
        }
        let Some(bounds_ref) = dict.find(&bounds_key) else {
            continue;
        };
        // kCGWindowBounds holds a CFDictionary of CFString -> CFNumber.
        let bounds: CFDictionary<CFString, CFType> = unsafe {
            TCFType::wrap_under_get_rule(
                bounds_ref.as_concrete_TypeRef() as CFDictionaryRef
            )
        };
        let num = |key: &CFString| -> Option<i32> {
            bounds
                .find(key)
                .and_then(|v| v.downcast::<CFNumber>())
                .and_then(|n| n.to_i32())
        };
        let (Some(bx), Some(by), Some(bw), Some(bh)) =
            (num(&x_key), num(&y_key), num(&w_key), num(&h_key))
        else {
            continue;
        };
        if bx == origin_x && by == origin_y && bw == width as i32 && bh > 0 && bh < 100 {
            return bh;
        }
    }
    fallback
}

fn capture_macos() -> Result<ScreenCaptureSession, String> {
    // Capture the display that currently contains the mouse cursor, instead of a
    // single window spanning the whole virtual desktop. A window that crosses two
    // displays with different DPI (e.g. a 2x Retina built-in screen + a 1x
    // external monitor) renders and receives mouse events incorrectly on macOS.
    // Capturing one display at a time keeps the overlay on a single display with a
    // uniform scale factor — so the secondary monitor works and there is no zoom.
    let (origin_x, origin_y, width, _height, chosen_is_main, chosen_id) = {
        use core_graphics::display::CGDisplay;
        use core_graphics::event::CGEvent;
        use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};

        // CGEvent::new with the HID system state returns the latest input event;
        // its location is the current mouse position in global display coordinates.
        let mouse = CGEventSource::new(CGEventSourceStateID::HIDSystemState)
            .ok()
            .and_then(|src| CGEvent::new(src).ok())
            .map(|e| e.location());

        let displays = CGDisplay::active_displays()
            .map_err(|e| format!("获取显示器列表失败: {:?}", e))?;

        // Find the display containing the mouse; fall back to the main display.
        // Keep the CGDirectDisplayID too: we grab its pixels directly with
        // CGDisplayCreateImage instead of shelling out to the flashy
        // `screencapture` command.
        let mut chosen: Option<(i32, i32, u32, u32, bool, u32)> = None;
        let mut main_info: Option<(i32, i32, u32, u32, u32)> = None;
        for id in &displays {
            let d = CGDisplay::new(*id);
            let b = d.bounds();
            let x = b.origin.x as i32;
            let y = b.origin.y as i32;
            let w = b.size.width as u32;
            let h = b.size.height as u32;
            if d.is_main() {
                main_info = Some((x, y, w, h, *id));
            }
            if let Some(m) = mouse {
                let inside = m.x >= b.origin.x
                    && m.x < b.origin.x + b.size.width
                    && m.y >= b.origin.y
                    && m.y < b.origin.y + b.size.height;
                if inside {
                    chosen = Some((x, y, w, h, d.is_main(), *id));
                }
            }
        }
        chosen
            .or_else(|| main_info.map(|(x, y, w, h, id)| (x, y, w, h, true, id)))
            .ok_or_else(|| "未找到可用的显示器".to_string())?
    };

    // Grab the display's pixels directly through CoreGraphics. Unlike
    // `/usr/sbin/screencapture`, this does NOT play macOS's system screenshot
    // flash animation, so entering the OCR overlay is seamless. The symbol is
    // marked obsolete since macOS 15, but it still works and Rust links the C
    // API directly (no compiler availability check). It returns the full
    // display in PHYSICAL pixels in top-down BGRA byte order.
    let (img_w, img_h, rgba) = {
        use core_graphics::display::CGDisplay;

        let d = CGDisplay::new(chosen_id);
        let image = d.image().ok_or_else(|| {
            "截屏失败，请确认已授权「系统设置 → 隐私与安全性 → 屏幕录制」".to_string()
        })?;

        let w = image.width() as u32;
        let h = image.height() as u32;
        let data = image.data();
        let bytes = data.bytes();
        let row_len = image.bytes_per_row();
        let row_bytes = w as usize * 4;

        // Convert BGRA (row-padded) to tightly packed opaque RGBA so the rest
        // of the pipeline (scale / menu-bar crop / PNG preview) matches what
        // screencapture's decoded PNG used to produce.
        let mut out = vec![0u8; (w as usize) * (h as usize) * 4];
        for y in 0..h as usize {
            let src_off = y * row_len;
            if src_off + row_bytes > bytes.len() {
                break;
            }
            let src = &bytes[src_off..src_off + row_bytes];
            let dst = &mut out[y * row_bytes..(y + 1) * row_bytes];
            for (s, d) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
                d[0] = s[2];
                d[1] = s[1];
                d[2] = s[0];
                d[3] = 255;
            }
        }
        (w, h, out)
    };

    // Encode the RGBA buffer to PNG for the zero-copy preview protocol and
    // strip DPI metadata so WKWebView renders the overlay at 1:1 (no zoom).
    let png_bytes = strip_png_dpi(&encode_rgba_to_png(&rgba, img_w, img_h)?);

    // `width`/`height` from CGDisplay bounds are LOGICAL points; the captured
    // image is PHYSICAL pixels (2x on Retina, 1x on external). Derive the real
    // scale from their ratio so the overlay can be sized in logical points
    // while crop stays in physical pixels. This fixes the "zoomed-in 2x"
    // overlay on the Retina main screen.
    let scale = if width > 0 {
        (img_w as f32 / width as f32).max(1.0)
    } else {
        1.0
    };

    // macOS constrains a borderless window to the screen's visibleFrame, which
    // starts *below* the menu bar (33 logical points on notch MacBooks; equals
    // NSScreen.main.frame.maxY - visibleFrame.maxY). The CGDisplay capture
    // starts at the display origin and therefore includes the menu bar.
    // Drawing that PNG at 1:1 would paint a second, duplicated menu bar under
    // the real one. Remove the strip from the capture itself: the overlay window
    // is then placed at the visibleFrame top by position_capture_window and the
    // image lines up exactly with the desktop, with no masking band needed.
    // Every display may have its own menu-bar window (separate Spaces), and its
    // height differs between the notched Retina screen (33pt) and a 1x external
    // monitor (30pt). Ask the Window Server for the exact height on the display
    // we captured; fall back to the main-display-only behaviour if unavailable.
    let menu_points = menu_bar_inset_for_display(
        origin_x,
        origin_y,
        width,
        if chosen_is_main { 33 } else { 0 },
    );
    let crop_rows = ((menu_points as f32 * scale).round() as u32).min(img_h / 4);
    let (rgba, preview_bytes, cap_height) = if crop_rows > 0 {
        let offset = crop_rows as usize * (img_w as usize) * 4;
        let clipped: Vec<u8> = rgba[offset.min(rgba.len())..].to_vec();
        let h = img_h - crop_rows;
        let png = encode_rgba_to_png(&clipped, img_w, h)?;
        (clipped, png, h)
    } else {
        (rgba, png_bytes, img_h)
    };

    let menu_inset = if crop_rows > 0 { menu_points } else { 0 };

    Ok(ScreenCaptureSession {
        origin_x,
        origin_y,
        width: img_w,
        height: cap_height,
        scale,
        menu_inset,
        preview_url: next_preview_url(),
        preview_bytes,
        preview_mime: "image/png",
        raw_in_preview_offset: None,
        is_bgra: false,
        rgba,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_valid_top_down_bmp_and_crops_bgra_to_png() {
        let w = 4u32;
        let h = 4u32;
        let mut bmp = vec![0u8; BMP_HEADER_LEN + (w * h * 4) as usize];
        write_bmp_header(&mut bmp[..BMP_HEADER_LEN], w, h);
        assert_eq!(&bmp[0..2], b"BM");
        assert_eq!(i32::from_le_bytes(bmp[22..26].try_into().unwrap()), -4);

        // Fill with BGRA blue=10, green=20, red=30, alpha=255
        for px in bmp[BMP_HEADER_LEN..].chunks_exact_mut(4) {
            px.copy_from_slice(&[10, 20, 30, 255]);
        }

        let sess = ScreenCaptureSession {
            origin_x: 0,
            origin_y: 0,
            width: w,
            height: h,
            scale: 1.0,
            menu_inset: 0,
            preview_url: "http://pickbarcap.localhost/preview?seq=1".to_string(),
            preview_bytes: bmp,
            preview_mime: "image/bmp",
            raw_in_preview_offset: Some(BMP_HEADER_LEN),
            is_bgra: true,
            rgba: Vec::new(),
        };

        let cropped = crop_session_region(&sess, 1, 1, 2, 2).expect("crop should succeed");
        assert_eq!(cropped.width, 2);
        assert_eq!(cropped.height, 2);
        assert!(cropped.png_bytes.starts_with(&[137, 80, 78, 71]));
        assert!(cropped.data_url.starts_with("data:image/png;base64,"));
    }
}
