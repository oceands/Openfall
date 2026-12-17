use crate::driver::DriverError;

/// Converts a strided BGRA8 buffer (as returned by CoreGraphics `CGDataProvider`)
/// into tightly packed RGBA8 pixels.
pub fn bgra_stride_to_rgba(
    width: u32,
    height: u32,
    bytes_per_row: usize,
    src: &[u8],
) -> Result<Vec<u8>, DriverError> {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 {
        return Err(DriverError::CaptureFailed("zero CGImage dimensions".into()));
    }
    let min_stride = w * 4;
    if bytes_per_row < min_stride {
        return Err(DriverError::CaptureFailed(format!(
            "bytes_per_row {bytes_per_row} < minimum {min_stride}"
        )));
    }
    if src.len() < (h - 1) * bytes_per_row + min_stride {
        return Err(DriverError::CaptureFailed(
            "CoreGraphics pixel buffer shorter than expected".into(),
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

#[cfg(target_os = "macos")]
mod imp {
    use super::*;
    use core_foundation::base::{CFRelease, CFTypeRef};
    use core_foundation::data::{CFDataGetBytePtr, CFDataGetLength, CFDataRef};
    use core_graphics::geometry::{CGPoint, CGRect, CGSize};
    use std::ffi::c_void;

    const K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY: u32 = 1 << 0;
    const K_CG_NULL_WINDOW_ID: u32 = 0;
    const K_CG_WINDOW_IMAGE_BOUNDS_IGNORE_FRAMING: u32 = 1 << 0;

    type CGImageRef = *const c_void;
    type CGDataProviderRef = *const c_void;

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGWindowListCreateImage(
            screen_bounds: CGRect,
            list_option: u32,
            window_id: u32,
            image_option: u32,
        ) -> CGImageRef;
        fn CGImageGetWidth(image: CGImageRef) -> usize;
        fn CGImageGetHeight(image: CGImageRef) -> usize;
        fn CGImageGetBytesPerRow(image: CGImageRef) -> usize;
        fn CGImageGetDataProvider(image: CGImageRef) -> CGDataProviderRef;
        fn CGDataProviderCopyData(provider: CGDataProviderRef) -> CFDataRef;
        fn CGPreflightScreenCaptureAccess() -> bool;
    }

    pub fn has_screen_capture_permission() -> bool {
        unsafe { CGPreflightScreenCaptureAccess() }
    }

    pub fn capture_screen_rgba() -> Result<(u32, u32, Vec<u8>), DriverError> {
        unsafe {
            let infinite = CGRect::new(
                &CGPoint::new(f64::INFINITY, f64::INFINITY),
                &CGSize::new(0.0, 0.0),
            );
            // CGRectNull / CGRectInfinite: use huge rect or CGDisplayBounds(CGMainDisplayID())
            let main_id = core_graphics::display::CGDisplay::main().id;
            let bounds = core_graphics::display::CGDisplay::new(main_id).bounds();
            let _ = infinite;

            let cg_img = CGWindowListCreateImage(
                bounds,
                K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY,
                K_CG_NULL_WINDOW_ID,
                K_CG_WINDOW_IMAGE_BOUNDS_IGNORE_FRAMING,
            );
            if cg_img.is_null() {
                return Err(DriverError::CaptureFailed(
                    "CGWindowListCreateImage returned null (check Screen Recording permission)"
                        .to_string(),
                ));
            }

            struct ImageGuard(CGImageRef);
            impl Drop for ImageGuard {
                fn drop(&mut self) {
                    unsafe { CFRelease(self.0 as CFTypeRef) }
                }
            }
            let _img_guard = ImageGuard(cg_img);

            let width = CGImageGetWidth(cg_img) as u32;
            let height = CGImageGetHeight(cg_img) as u32;
            let bytes_per_row = CGImageGetBytesPerRow(cg_img);
            let provider = CGImageGetDataProvider(cg_img);
            if provider.is_null() {
                return Err(DriverError::CaptureFailed(
                    "CGImageGetDataProvider returned null".into(),
                ));
            }
            let data_ref = CGDataProviderCopyData(provider);
            if data_ref.is_null() {
                return Err(DriverError::CaptureFailed(
                    "CGDataProviderCopyData returned null".into(),
                ));
            }
            struct DataGuard(CFDataRef);
            impl Drop for DataGuard {
                fn drop(&mut self) {
                    unsafe { CFRelease(self.0 as CFTypeRef) }
                }
            }
            let _data_guard = DataGuard(data_ref);

            let ptr = CFDataGetBytePtr(data_ref);
            let len = CFDataGetLength(data_ref) as usize;
            let slice = std::slice::from_raw_parts(ptr, len);
            let rgba = bgra_stride_to_rgba(width, height, bytes_per_row, slice)?;
            Ok((width, height, rgba))
        }
    }
}

#[cfg(target_os = "macos")]
pub use imp::*;

#[cfg(not(target_os = "macos"))]
pub fn capture_screen_rgba() -> Result<(u32, u32, Vec<u8>), DriverError> {
    Err(DriverError::PlatformUnavailable(
        "macOS capture unavailable on this OS".to_string(),
    ))
}
