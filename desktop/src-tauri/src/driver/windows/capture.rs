use crate::driver::DriverError;

#[cfg(target_os = "windows")]
mod imp {
    use super::*;
    use std::sync::{Mutex, OnceLock};
    use windows::core::Interface;
    use windows::Win32::Foundation::{HMODULE, HWND};
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
    use windows::Win32::Graphics::Direct3D11::{
        D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
        D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE,
        D3D11_MAP_READ, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
    };
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
    use windows::Win32::Graphics::Dxgi::{
        IDXGIDevice, IDXGIOutput1, IDXGIOutputDuplication, IDXGIResource,
        DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
    };
    use windows::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC,
        GetDIBits, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CAPTUREBLT,
        DIB_RGB_COLORS, HBITMAP, HDC, SRCCOPY,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN};

    struct DcGuard(HWND, HDC);
    impl Drop for DcGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = ReleaseDC(self.0, self.1);
            }
        }
    }

    struct MemDcGuard(HDC);
    impl Drop for MemDcGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = DeleteDC(self.0);
            }
        }
    }

    struct BitmapGuard(HBITMAP);
    impl Drop for BitmapGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = DeleteObject(self.0);
            }
        }
    }

    fn bgra_row_to_rgba(src: &[u8], dst: &mut [u8]) {
        for (s, d) in src.chunks_exact(4).zip(dst.chunks_exact_mut(4)) {
            d[0] = s[2];
            d[1] = s[1];
            d[2] = s[0];
            d[3] = 255;
        }
    }

    struct DxgiSession {
        device: ID3D11Device,
        context: ID3D11DeviceContext,
        duplication: IDXGIOutputDuplication,
        staging: Option<(u32, u32, ID3D11Texture2D)>,
        last_frame: Option<(u32, u32, Vec<u8>)>,
    }

    // COM pointers in D3D11/DXGI are safe to synchronize behind a Mutex.
    unsafe impl Send for DxgiSession {}
    unsafe impl Sync for DxgiSession {}

    static DXGI_SESSION: OnceLock<Mutex<Option<DxgiSession>>> = OnceLock::new();

    impl DxgiSession {
        fn create() -> Result<Self, DriverError> {
            unsafe {
                let mut device: Option<ID3D11Device> = None;
                let mut context: Option<ID3D11DeviceContext> = None;
                D3D11CreateDevice(
                    None,
                    D3D_DRIVER_TYPE_HARDWARE,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )
                .map_err(|e| DriverError::CaptureFailed(format!("D3D11CreateDevice failed: {e}")))?;

                let device =
                    device.ok_or_else(|| DriverError::CaptureFailed("missing D3D11 device".into()))?;
                let context = context
                    .ok_or_else(|| DriverError::CaptureFailed("missing D3D11 context".into()))?;

                let dxgi_device: IDXGIDevice = device
                    .cast()
                    .map_err(|e| DriverError::CaptureFailed(format!("IDXGIDevice cast: {e}")))?;
                let adapter = dxgi_device
                    .GetAdapter()
                    .map_err(|e| DriverError::CaptureFailed(format!("GetAdapter: {e}")))?;
                let output = adapter
                    .EnumOutputs(0)
                    .map_err(|e| DriverError::CaptureFailed(format!("EnumOutputs(0): {e}")))?;
                let output1: IDXGIOutput1 = output
                    .cast()
                    .map_err(|e| DriverError::CaptureFailed(format!("IDXGIOutput1 cast: {e}")))?;
                let duplication: IDXGIOutputDuplication = output1
                    .DuplicateOutput(&device)
                    .map_err(|e| DriverError::CaptureFailed(format!("DuplicateOutput: {e}")))?;

                Ok(Self {
                    device,
                    context,
                    duplication,
                    staging: None,
                    last_frame: None,
                })
            }
        }

        fn acquire_frame(&mut self) -> Result<(u32, u32, Vec<u8>), DriverError> {
            unsafe {
                let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
                let mut resource: Option<IDXGIResource> = None;

                let mut acquired = false;
                if self.last_frame.is_some() {
                    match self.duplication.AcquireNextFrame(0, &mut frame_info, &mut resource) {
                        Ok(()) => acquired = true,
                        Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => {
                            return Ok(self.last_frame.as_ref().unwrap().clone());
                        }
                        Err(e) => {
                            return Err(DriverError::CaptureFailed(format!(
                                "DXGI AcquireNextFrame failed: {e}"
                            )));
                        }
                    }
                } else {
                    for _ in 0..3 {
                        match self.duplication.AcquireNextFrame(50, &mut frame_info, &mut resource) {
                            Ok(()) => {
                                acquired = true;
                                break;
                            }
                            Err(_) => {
                                std::thread::sleep(std::time::Duration::from_millis(16));
                            }
                        }
                    }
                }
                if !acquired {
                    return Err(DriverError::CaptureFailed(
                        "DXGI AcquireNextFrame timeout".to_string(),
                    ));
                }

                struct FrameRelease<'a>(&'a IDXGIOutputDuplication);
                impl<'a> Drop for FrameRelease<'a> {
                    fn drop(&mut self) {
                        unsafe {
                            let _ = self.0.ReleaseFrame();
                        }
                    }
                }
                let _release = FrameRelease(&self.duplication);

                let resource = resource
                    .ok_or_else(|| DriverError::CaptureFailed("missing DXGI resource".into()))?;
                let tex: ID3D11Texture2D = resource
                    .cast()
                    .map_err(|e| DriverError::CaptureFailed(format!("ID3D11Texture2D cast: {e}")))?;

                let mut desc = D3D11_TEXTURE2D_DESC::default();
                tex.GetDesc(&mut desc);
                if desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM {
                    return Err(DriverError::CaptureFailed(format!(
                        "unsupported DXGI pixel format {:?}",
                        desc.Format
                    )));
                }

                let need_new_staging = match &self.staging {
                    Some((sw, sh, _)) => *sw != desc.Width || *sh != desc.Height,
                    None => true,
                };
                if need_new_staging {
                    let mut staging_desc = desc;
                    staging_desc.Usage = D3D11_USAGE_STAGING;
                    staging_desc.BindFlags = 0;
                    staging_desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
                    staging_desc.MiscFlags = 0;

                    let mut created: Option<ID3D11Texture2D> = None;
                    self.device
                        .CreateTexture2D(&staging_desc, None, Some(&mut created))
                        .map_err(|e| {
                            DriverError::CaptureFailed(format!("CreateTexture2D staging: {e}"))
                        })?;
                    let staging_tex = created.ok_or_else(|| {
                        DriverError::CaptureFailed("missing staging texture".into())
                    })?;
                    self.staging = Some((desc.Width, desc.Height, staging_tex));
                }

                let staging = &self.staging.as_ref().unwrap().2;
                self.context.CopyResource(staging, &tex);

                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                self.context
                    .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                    .map_err(|e| DriverError::CaptureFailed(format!("Map staging: {e}")))?;

                let w = desc.Width as usize;
                let h = desc.Height as usize;
                let row_pitch = mapped.RowPitch as usize;
                let src_ptr = mapped.pData as *const u8;
                let mut rgba = vec![0u8; w * h * 4];
                for y in 0..h {
                    let src_row = std::slice::from_raw_parts(src_ptr.add(y * row_pitch), w * 4);
                    let dst_row = &mut rgba[y * w * 4..(y + 1) * w * 4];
                    bgra_row_to_rgba(src_row, dst_row);
                }
                self.context.Unmap(staging, 0);

                self.last_frame = Some((desc.Width, desc.Height, rgba.clone()));
                Ok((desc.Width, desc.Height, rgba))
            }
        }
    }

    pub fn capture_dxgi() -> Result<(u32, u32, Vec<u8>), DriverError> {
        let lock = DXGI_SESSION.get_or_init(|| Mutex::new(None));
        let mut guard = lock.lock().unwrap();

        if let Some(session) = guard.as_mut() {
            match session.acquire_frame() {
                Ok(frame) => return Ok(frame),
                Err(_) => {
                    // Session lost (desktop switch / UAC / mode change); drop and recreate once.
                    *guard = None;
                }
            }
        }

        let mut fresh = DxgiSession::create()?;
        let frame = fresh.acquire_frame()?;
        *guard = Some(fresh);
        Ok(frame)
    }

    pub fn capture_gdi_bitblt() -> Result<(u32, u32, Vec<u8>), DriverError> {
        unsafe {
            let width = GetSystemMetrics(SM_CXSCREEN);
            let height = GetSystemMetrics(SM_CYSCREEN);
            if width <= 0 || height <= 0 {
                return Err(DriverError::CaptureFailed(
                    "invalid primary screen dimensions".to_string(),
                ));
            }
            let screen_dc = GetDC(HWND::default());
            if screen_dc.0.is_null() {
                return Err(DriverError::CaptureFailed("GetDC failed".to_string()));
            }
            let _screen_guard = DcGuard(HWND::default(), screen_dc);

            let mem_dc = CreateCompatibleDC(screen_dc);
            if mem_dc.0.is_null() {
                return Err(DriverError::CaptureFailed(
                    "CreateCompatibleDC failed".to_string(),
                ));
            }
            let _mem_guard = MemDcGuard(mem_dc);

            let bmp = CreateCompatibleBitmap(screen_dc, width, height);
            if bmp.0.is_null() {
                return Err(DriverError::CaptureFailed(
                    "CreateCompatibleBitmap failed".to_string(),
                ));
            }
            let _bmp_guard = BitmapGuard(bmp);

            let old_obj = SelectObject(mem_dc, bmp);
            let blt_res = BitBlt(
                mem_dc,
                0,
                0,
                width,
                height,
                screen_dc,
                0,
                0,
                SRCCOPY | CAPTUREBLT,
            );
            SelectObject(mem_dc, old_obj);
            blt_res.map_err(|e| DriverError::CaptureFailed(format!("BitBlt failed: {e}")))?;

            let mut bmi = BITMAPINFO::default();
            bmi.bmiHeader = BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            };

            let byte_len = (width as usize) * (height as usize) * 4;
            let mut bgra = vec![0u8; byte_len];
            let scan_lines = GetDIBits(
                mem_dc,
                bmp,
                0,
                height as u32,
                Some(bgra.as_mut_ptr() as *mut std::ffi::c_void),
                &mut bmi,
                DIB_RGB_COLORS,
            );
            if scan_lines == 0 {
                return Err(DriverError::CaptureFailed("GetDIBits failed".to_string()));
            }

            let mut rgba = vec![0u8; byte_len];
            bgra_row_to_rgba(&bgra, &mut rgba);
            Ok((width as u32, height as u32, rgba))
        }
    }

    /// Captures the primary display via DXGI Desktop Duplication with automatic GDI `BitBlt` fallback.
    pub fn capture_screen_rgba() -> Result<(u32, u32, Vec<u8>), DriverError> {
        match capture_dxgi() {
            Ok(frame) => Ok(frame),
            Err(_) => capture_gdi_bitblt(),
        }
    }
}

#[cfg(target_os = "windows")]
pub use imp::*;

#[cfg(not(target_os = "windows"))]
pub fn capture_screen_rgba() -> Result<(u32, u32, Vec<u8>), DriverError> {
    Err(DriverError::PlatformUnavailable(
        "Windows capture unavailable on this OS".to_string(),
    ))
}

/// Masks every pixel outside `allowed_rects` (left, top, right, bottom) to solid black (`#000000ff`).
/// Used in Private mode so non-target apps, desktop wallpaper, and notifications never leave the machine.
pub fn mask_rgba_outside_rects(
    width: u32,
    height: u32,
    rgba: &mut [u8],
    allowed_rects: &[(i32, i32, i32, i32)],
) {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 || rgba.len() < w * h * 4 {
        return;
    }

    let clipped: Vec<(usize, usize, usize, usize)> = allowed_rects
        .iter()
        .filter_map(|&(l, t, r, b)| {
            let x0 = l.clamp(0, width as i32) as usize;
            let y0 = t.clamp(0, height as i32) as usize;
            let x1 = r.clamp(0, width as i32) as usize;
            let y1 = b.clamp(0, height as i32) as usize;
            if x1 > x0 && y1 > y0 {
                Some((x0, y0, x1, y1))
            } else {
                None
            }
        })
        .collect();

    for y in 0..h {
        let row_start = y * w * 4;
        let row = &mut rgba[row_start..row_start + w * 4];
        if clipped.is_empty() {
            for px in row.chunks_exact_mut(4) {
                px[0] = 0;
                px[1] = 0;
                px[2] = 0;
                px[3] = 255;
            }
            continue;
        }
        for (x, px) in row.chunks_exact_mut(4).enumerate() {
            let inside = clipped
                .iter()
                .any(|&(x0, y0, x1, y1)| x >= x0 && x < x1 && y >= y0 && y < y1);
            if !inside {
                px[0] = 0;
                px[1] = 0;
                px[2] = 0;
                px[3] = 255;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::mask_rgba_outside_rects;

    #[test]
    fn test_mask_rgba_outside_rects_preserves_target_and_blacks_out_exterior() {
        let w = 4u32;
        let h = 4u32;
        let mut rgba = vec![200u8; (w * h * 4) as usize];

        mask_rgba_outside_rects(w, h, &mut rgba, &[(1, 1, 3, 3)]);

        for y in 0..h as usize {
            for x in 0..w as usize {
                let idx = (y * (w as usize) + x) * 4;
                if (1..3).contains(&x) && (1..3).contains(&y) {
                    assert_eq!(&rgba[idx..idx + 4], &[200, 200, 200, 200]);
                } else {
                    assert_eq!(&rgba[idx..idx + 4], &[0, 0, 0, 255]);
                }
            }
        }
    }

    #[test]
    fn test_mask_rgba_outside_rects_empty_masks_all_fail_closed() {
        let mut rgba = vec![123u8; 2 * 2 * 4];
        mask_rgba_outside_rects(2, 2, &mut rgba, &[]);
        for px in rgba.chunks_exact(4) {
            assert_eq!(px, &[0, 0, 0, 255]);
        }
    }
}
