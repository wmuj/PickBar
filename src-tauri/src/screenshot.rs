use base64::Engine;
use serde::{Deserialize, Serialize};
use std::io::Cursor;
use std::sync::atomic::{AtomicU64, Ordering};

static CAPTURE_SEQ: AtomicU64 = AtomicU64::new(1);
const BMP_HEADER_LEN: usize = 54;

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
fn capture_macos() -> Result<ScreenCaptureSession, String> {
    let tmp = std::env::temp_dir().join(format!("pickbar_shot_{}.png", uuid::Uuid::new_v4()));
    let status = std::process::Command::new("/usr/sbin/screencapture")
        .args(["-x", "-m", tmp.to_str().unwrap_or("")])
        .status()
        .map_err(|e| format!("调用 macOS screencapture 失败: {}", e))?;

    if !status.success() {
        let _ = std::fs::remove_file(&tmp);
        return Err("截屏未授权或已取消，请在「系统设置 → 隐私与安全性 → 录屏」勾选 PickBar".to_string());
    }

    let png_bytes = std::fs::read(&tmp).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&tmp);

    let decoder = png::Decoder::new(Cursor::new(&png_bytes));
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
    let raw = &buf[..info.buffer_size()];

    let rgba = match info.color_type {
        png::ColorType::Rgba => raw.to_vec(),
        png::ColorType::Rgb => {
            let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
            for c in raw.chunks_exact(3) {
                out.extend_from_slice(&[c[0], c[1], c[2], 255]);
            }
            out
        }
        _ => return Err("不支持的 macOS 截屏像素格式".to_string()),
    };

    Ok(ScreenCaptureSession {
        origin_x: 0,
        origin_y: 0,
        width: info.width,
        height: info.height,
        preview_url: next_preview_url(),
        preview_bytes: png_bytes,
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
