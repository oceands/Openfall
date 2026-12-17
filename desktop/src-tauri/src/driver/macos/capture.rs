use crate::driver::DriverError;

/// Converts a strided BGRA8 buffer into tightly packed RGBA8 pixels.
pub fn bgra_stride_to_rgba(
    width: u32,
    height: u32,
    bytes_per_row: usize,
    src: &[u8],
) -> Result<Vec<u8>, DriverError> {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 {
        return Err(DriverError::CaptureFailed("zero image dimensions".into()));
    }
    let min_stride = w * 4;
    if bytes_per_row < min_stride {
        return Err(DriverError::CaptureFailed(format!(
            "bytes_per_row {bytes_per_row} < minimum {min_stride}"
        )));
    }
    if src.len() < (h - 1) * bytes_per_row + min_stride {
        return Err(DriverError::CaptureFailed(
            "pixel buffer shorter than expected".into(),
        ));
    }

    let mut rgba = vec![0u8; w * h * 4];
    for y in 0..h {
        let src_row = &src[y * bytes_per_row..y * bytes_per_row + min_stride];
        let dst_row = &mut rgba[y * min_stride..(y + 1) * min_stride];
        for (s, d) in src_row.chunks_exact(4).zip(dst_row.chunks_exact_mut(4)) {
            d[0] = s[2];
            d[1] = s[1];
            d[2] = s[0];
            d[3] = 255;
        }
    }
    Ok(rgba)
}

/// Decodes an uncompressed 24-bit or 32-bit Windows BMP byte buffer into RGBA8 pixels.
/// Used by macOS pre-14.0 `screencapture -x -t bmp` fallback and cross-platform tests.
pub fn decode_bmp_to_rgba(bmp: &[u8]) -> Result<(u32, u32, Vec<u8>), DriverError> {
    if bmp.len() < 54 || &bmp[0..2] != b"BM" {
        return Err(DriverError::CaptureFailed("invalid BMP header".into()));
    }
    let pixel_offset = u32::from_le_bytes([bmp[10], bmp[11], bmp[12], bmp[13]]) as usize;
    let dib_size = u32::from_le_bytes([bmp[14], bmp[15], bmp[16], bmp[17]]) as usize;
    if dib_size < 40 || bmp.len() < pixel_offset {
        return Err(DriverError::CaptureFailed("truncated BMP DIB header".into()));
    }
    let width = i32::from_le_bytes([bmp[18], bmp[19], bmp[20], bmp[21]]);
    let raw_height = i32::from_le_bytes([bmp[22], bmp[23], bmp[24], bmp[25]]);
    let bpp = u16::from_le_bytes([bmp[28], bmp[29]]);
    let compression = u32::from_le_bytes([bmp[30], bmp[31], bmp[32], bmp[33]]);
    if width <= 0 || raw_height == 0 || (bpp != 24 && bpp != 32) || (compression != 0 && compression != 3) {
        return Err(DriverError::CaptureFailed(format!(
            "unsupported BMP format {width}x{raw_height} bpp={bpp} comp={compression}"
        )));
    }

    let w = width as usize;
    let h = raw_height.unsigned_abs() as usize;
    let top_down = raw_height < 0;
    let bytes_per_pixel = (bpp / 8) as usize;
    let row_stride = ((w * bytes_per_pixel) + 3) & !3;
    if bmp.len() < pixel_offset + row_stride * h {
        return Err(DriverError::CaptureFailed("truncated BMP pixel array".into()));
    }

    let mut rgba = vec![0u8; w * h * 4];
    for y in 0..h {
        let src_row_idx = if top_down { y } else { h - 1 - y };
        let src_row = &bmp[pixel_offset + src_row_idx * row_stride..];
        let dst_row = &mut rgba[y * w * 4..(y + 1) * w * 4];
        for x in 0..w {
            let s = &src_row[x * bytes_per_pixel..];
            let d = &mut dst_row[x * 4..x * 4 + 4];
            d[0] = s[2];
            d[1] = s[1];
            d[2] = s[0];
            d[3] = 255;
        }
    }
    Ok((w as u32, h as u32, rgba))
}

#[cfg(target_os = "macos")]
mod imp {
    use super::*;

    extern "C" {
        fn CGPreflightScreenCaptureAccess() -> bool;
        fn openfall_sck_capture_display(
            out_rgba: *mut *mut u8,
            out_w: *mut u32,
            out_h: *mut u32,
        ) -> i32;
        fn openfall_sck_capture_window_for_pid(
            pid: u32,
            out_rgba: *mut *mut u8,
            out_w: *mut u32,
            out_h: *mut u32,
        ) -> i32;
        fn openfall_sck_free(ptr: *mut u8);
    }

    struct SckBufferGuard(*mut u8);
    impl Drop for SckBufferGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { openfall_sck_free(self.0) };
            }
        }
    }

    pub fn has_screen_capture_permission() -> bool {
        unsafe { CGPreflightScreenCaptureAccess() }
    }

    fn capture_via_screencapture_cli() -> Result<(u32, u32, Vec<u8>), DriverError> {
        let tmp = std::env::temp_dir().join(format!("openfall-sck-fallback-{}.bmp", std::process::id()));
        let status = std::process::Command::new("/usr/sbin/screencapture")
            .args(["-x", "-t", "bmp"])
            .arg(&tmp)
            .status()
            .map_err(|e| DriverError::CaptureFailed(format!("screencapture fallback failed: {e}")))?;
        let bytes = std::fs::read(&tmp);
        let _ = std::fs::remove_file(&tmp);
        if !status.success() {
            return Err(DriverError::CaptureFailed(
                "screencapture failed (check Screen Recording permission)".into(),
            ));
        }
        decode_bmp_to_rgba(&bytes.map_err(|e| DriverError::CaptureFailed(e.to_string()))?)
    }

    /// Captures the main display via macOS ScreenCaptureKit (`SCScreenshotManager`),
    /// falling back to `screencapture` only on macOS versions below 14.0.
    pub fn capture_screen_rgba() -> Result<(u32, u32, Vec<u8>), DriverError> {
        let mut ptr: *mut u8 = std::ptr::null_mut();
        let mut w = 0u32;
        let mut h = 0u32;
        let rc = unsafe { openfall_sck_capture_display(&mut ptr, &mut w, &mut h) };
        if rc == 0 && !ptr.is_null() && w > 0 && h > 0 {
            let _guard = SckBufferGuard(ptr);
            let len = (w as usize) * (h as usize) * 4;
            let rgba = unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec();
            return Ok((w, h, rgba));
        }
        if rc == -99 {
            return capture_via_screencapture_cli();
        }
        Err(DriverError::CaptureFailed(format!(
            "ScreenCaptureKit display capture failed (code {rc}); check Screen Recording permission"
        )))
    }

    /// Captures only the target application's frontmost on-screen window via ScreenCaptureKit.
    pub fn capture_window_rgba(pid: u32) -> Result<(u32, u32, Vec<u8>), DriverError> {
        let mut ptr: *mut u8 = std::ptr::null_mut();
        let mut w = 0u32;
        let mut h = 0u32;
        let rc = unsafe { openfall_sck_capture_window_for_pid(pid, &mut ptr, &mut w, &mut h) };
        if rc == 0 && !ptr.is_null() && w > 0 && h > 0 {
            let _guard = SckBufferGuard(ptr);
            let len = (w as usize) * (h as usize) * 4;
            let rgba = unsafe { std::slice::from_raw_parts(ptr, len) }.to_vec();
            return Ok((w, h, rgba));
        }
        if rc == -99 {
            return capture_via_screencapture_cli();
        }
        capture_screen_rgba()
    }
}

#[cfg(target_os = "macos")]
pub use imp::*;

#[cfg(not(target_os = "macos"))]
pub fn capture_screen_rgba() -> Result<(u32, u32, Vec<u8>), DriverError> {
    Err(DriverError::PlatformUnavailable(
        "macOS ScreenCaptureKit capture unavailable on this OS".to_string(),
    ))
}

#[cfg(not(target_os = "macos"))]
pub fn capture_window_rgba(_pid: u32) -> Result<(u32, u32, Vec<u8>), DriverError> {
    Err(DriverError::PlatformUnavailable(
        "macOS ScreenCaptureKit window capture unavailable on this OS".to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::decode_bmp_to_rgba;

    #[test]
    fn test_decode_bmp_to_rgba_bottom_up_24bit() {
        // 2x2 uncompressed 24-bit BMP (row stride = 8 bytes, 2 BGR pixels + 2 padding bytes)
        let mut bmp = vec![0u8; 54 + 16];
        bmp[0..2].copy_from_slice(b"BM");
        bmp[10..14].copy_from_slice(&(54u32).to_le_bytes());
        bmp[14..18].copy_from_slice(&(40u32).to_le_bytes());
        bmp[18..22].copy_from_slice(&(2i32).to_le_bytes());
        bmp[22..26].copy_from_slice(&(2i32).to_le_bytes()); // bottom-up
        bmp[26..28].copy_from_slice(&(1u16).to_le_bytes());
        bmp[28..30].copy_from_slice(&(24u16).to_le_bytes());

        // Bottom row (y=1): blue (255,0,0 BGR), green (0,255,0 BGR)
        bmp[54..60].copy_from_slice(&[255, 0, 0, 0, 255, 0]);
        // Top row (y=0): red (0,0,255 BGR), white (255,255,255 BGR)
        bmp[62..68].copy_from_slice(&[0, 0, 255, 255, 255, 255]);

        let (w, h, rgba) = decode_bmp_to_rgba(&bmp).unwrap();
        assert_eq!((w, h), (2, 2));
        // Top row
        assert_eq!(&rgba[0..8], &[255, 0, 0, 255, 255, 255, 255, 255]);
        // Bottom row
        assert_eq!(&rgba[8..16], &[0, 0, 255, 255, 0, 255, 0, 255]);
    }
}
