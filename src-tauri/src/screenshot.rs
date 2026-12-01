use base64::Engine;
use serde::{Deserialize, Serialize};
use std::io::Cursor;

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
    /// Full-screen PNG preview encoded as `data:image/png;base64,...`
    pub preview_data_url: String,
    /// Raw RGBA buffer kept temporarily only while overlay is open, freed immediately on close/crop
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
pub fn crop_session_region(
    sess: &ScreenCaptureSession,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
) -> Result<CroppedScreenshot, String> {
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
            .copy_from_slice(&sess.rgba[src_off..src_off + dst_stride]);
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

/// Capture the full virtual desktop (Windows GDI BitBlt / macOS screencapture).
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

        let mut bgra = vec![0u8; (width * height * 4) as usize];
        let lines = if blt_ok {
            GetDIBits(
                hdc_mem,
                hbm,
                0,
                height,
                Some(bgra.as_mut_ptr() as *mut std::ffi::c_void),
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

        // Convert BGRA -> RGBA in-place (set alpha = 255)
        for px in bgra.chunks_exact_mut(4) {
            px.swap(0, 2);
            px[3] = 255;
        }

        let png_bytes = encode_rgba_to_png(&bgra, width, height)?;
        let b64 = base64::engine::general_purpose::STANDARD.encode(&png_bytes);

        Ok(ScreenCaptureSession {
            origin_x: vx,
            origin_y: vy,
            width,
            height,
            preview_data_url: format!("data:image/png;base64,{}", b64),
            rgba: bgra,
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

    let b64 = base64::engine::general_purpose::STANDARD.encode(&png_bytes);
    Ok(ScreenCaptureSession {
        origin_x: 0,
        origin_y: 0,
        width: info.width,
        height: info.height,
        preview_data_url: format!("data:image/png;base64,{}", b64),
        rgba,
    })
}
