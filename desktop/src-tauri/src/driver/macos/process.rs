use crate::driver::{DriverError, PrivateTarget};

/// Converts `proc_bsdinfo` `pbi_start_tvsec` and `pbi_start_tvusec` to nanoseconds.
pub fn bsdinfo_start_time_ns(tv_sec: u64, tv_usec: u64) -> u64 {
    tv_sec
        .saturating_mul(1_000_000_000)
        .saturating_add(tv_usec.saturating_mul(1_000))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacWindowCandidate {
    pub pid: u32,
    pub layer: i32,
    pub owner_name: String,
    pub window_name: String,
    pub is_onscreen: bool,
}

/// Selects the frontmost normal-layer (`layer == 0`) window excluding Openfall itself.
pub fn select_frontmost_non_openfall_window(
    candidates: &[MacWindowCandidate],
    self_pid: u32,
) -> Option<&MacWindowCandidate> {
    candidates.iter().find(|w| {
        w.is_onscreen
            && w.layer == 0
            && w.pid > 0
            && w.pid != self_pid
            && !w.owner_name.eq_ignore_ascii_case("Openfall")
    })
}

#[cfg(target_os = "macos")]
mod imp {
    use super::*;
    use core_foundation::array::{CFArrayGetCount, CFArrayGetValueAtIndex, CFArrayRef};
    use core_foundation::base::{CFRelease, CFTypeRef, TCFType};
    use core_foundation::dictionary::{CFDictionaryGetValueIfPresent, CFDictionaryRef};
    use core_foundation::number::{CFBooleanGetValue, CFBooleanRef, CFNumberGetValue, CFNumberRef, kCFNumberSInt32Type};
    use core_foundation::string::{CFString, CFStringRef};
    use std::ffi::c_void;

    const K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY: u32 = 1 << 0;
    const K_CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS: u32 = 1 << 4;
    const K_CG_NULL_WINDOW_ID: u32 = 0;

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGWindowListCopyWindowInfo(option: u32, relative_to_window: u32) -> CFArrayRef;
    }

    pub fn proc_start_time_ns(pid: u32) -> Result<u64, DriverError> {
        unsafe {
            let mut info: libc::proc_bsdinfo = std::mem::zeroed();
            let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
            let ret = libc::proc_pidinfo(
                pid as libc::c_int,
                libc::PROC_PIDTBSDINFO,
                0,
                &mut info as *mut _ as *mut c_void,
                size,
            );
            if ret <= 0 {
                return Err(DriverError::CaptureFailed(format!(
                    "proc_pidinfo(PROC_PIDTBSDINFO) failed for pid {pid}"
                )));
            }
            Ok(bsdinfo_start_time_ns(info.pbi_start_tvsec, info.pbi_start_tvusec))
        }
    }

    pub fn is_process_elevated(pid:u32)->Result<bool,DriverError>{
        unsafe{
            let mut info:libc::proc_bsdinfo=std::mem::zeroed();let size=std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
            if libc::proc_pidinfo(pid as libc::c_int,libc::PROC_PIDTBSDINFO,0,&mut info as *mut _ as *mut c_void,size)<=0{return Err(DriverError::CaptureFailed("Could not verify target permissions.".into()));}
            Ok(info.pbi_uid==0)
        }
    }

    unsafe fn dict_get_i32(dict: CFDictionaryRef, key: &str) -> Option<i32> {
        let cf_key = CFString::new(key);
        let mut val: *const c_void = std::ptr::null();
        if CFDictionaryGetValueIfPresent(
            dict,
            cf_key.as_concrete_TypeRef() as *const c_void,
            &mut val,
        ) != 0
            && !val.is_null()
        {
            let mut out: i32 = 0;
            if CFNumberGetValue(
                val as CFNumberRef,
                kCFNumberSInt32Type,
                &mut out as *mut i32 as *mut c_void,
            ) {
                return Some(out);
            }
        }
        None
    }

    unsafe fn dict_get_string(dict: CFDictionaryRef, key: &str) -> Option<String> {
        let cf_key = CFString::new(key);
        let mut val: *const c_void = std::ptr::null();
        if CFDictionaryGetValueIfPresent(
            dict,
            cf_key.as_concrete_TypeRef() as *const c_void,
            &mut val,
        ) != 0
            && !val.is_null()
        {
            let cf_str = CFString::wrap_under_get_rule(val as CFStringRef);
            return Some(cf_str.to_string());
        }
        None
    }

    unsafe fn dict_get_bool(dict: CFDictionaryRef, key: &str) -> Option<bool> {
        let cf_key = CFString::new(key);
        let mut val: *const c_void = std::ptr::null();
        if CFDictionaryGetValueIfPresent(
            dict,
            cf_key.as_concrete_TypeRef() as *const c_void,
            &mut val,
        ) != 0
            && !val.is_null()
        {
            return Some(CFBooleanGetValue(val as CFBooleanRef));
        }
        None
    }

    pub fn active_window_and_target() -> Result<Option<(PrivateTarget, String)>, DriverError> {
        unsafe {
            let list = CGWindowListCopyWindowInfo(
                K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY | K_CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS,
                K_CG_NULL_WINDOW_ID,
            );
            if list.is_null() {
                return Ok(None);
            }
            let count = CFArrayGetCount(list);
            let mut candidates = Vec::with_capacity(count as usize);
            for i in 0..count {
                let dict = CFArrayGetValueAtIndex(list, i) as CFDictionaryRef;
                if dict.is_null() {
                    continue;
                }
                let pid = dict_get_i32(dict, "kCGWindowOwnerPID").unwrap_or(0).max(0) as u32;
                let layer = dict_get_i32(dict, "kCGWindowLayer").unwrap_or(0);
                let owner_name = dict_get_string(dict, "kCGWindowOwnerName").unwrap_or_default();
                let window_name = dict_get_string(dict, "kCGWindowName").unwrap_or_default();
                let is_onscreen = dict_get_bool(dict, "kCGWindowIsOnscreen").unwrap_or(true);
                candidates.push(MacWindowCandidate {
                    pid,
                    layer,
                    owner_name,
                    window_name,
                    is_onscreen,
                });
            }
            CFRelease(list as CFTypeRef);

            let self_pid = std::process::id();
            let Some(chosen) = select_frontmost_non_openfall_window(&candidates, self_pid) else {
                return Ok(None);
            };
            let start_time_ns = proc_start_time_ns(chosen.pid)?;
            Ok(Some((
                PrivateTarget {
                    pid: chosen.pid,
                    start_time_ns,
                    app_name: chosen.owner_name.clone(),
                },
                chosen.window_name.clone(),
            )))
        }
    }

    pub fn active_app_identity() -> Result<Option<PrivateTarget>, DriverError> {
        Ok(active_window_and_target()?.map(|(t, _)| t))
    }

    pub fn is_elevated_admin_foreground() -> Result<bool, DriverError> {
        // On macOS, root-owned (uid 0) foreground processes indicate elevated privilege.
        if let Some((target, _)) = active_window_and_target()? {
            unsafe {
                let mut info: libc::proc_bsdinfo = std::mem::zeroed();
                let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
                let ret = libc::proc_pidinfo(
                    target.pid as libc::c_int,
                    libc::PROC_PIDTBSDINFO,
                    0,
                    &mut info as *mut _ as *mut c_void,
                    size,
                );
                if ret > 0 {
                    return Ok(info.pbi_uid == 0);
                }
            }
        }
        Ok(false)
    }
}

#[cfg(target_os = "macos")]
pub use imp::*;

#[cfg(not(target_os = "macos"))]
pub fn active_app_identity() -> Result<Option<PrivateTarget>, DriverError> {
    Err(DriverError::PlatformUnavailable(
        "macOS process module unavailable on this OS".to_string(),
    ))
}

#[cfg(not(target_os = "macos"))]
pub fn is_elevated_admin_foreground() -> Result<bool, DriverError> {
    Err(DriverError::PlatformUnavailable(
        "macOS process module unavailable on this OS".to_string(),
    ))
}
