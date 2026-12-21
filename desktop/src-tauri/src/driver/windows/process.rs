use crate::driver::{DriverError, PrivateTarget};

#[cfg(target_os = "windows")]
mod imp {
    use super::*;
    use std::collections::HashSet;
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    use std::sync::{Mutex, OnceLock};
    use windows::core::PWSTR;
    use windows::Win32::Foundation::{
        CloseHandle, BOOL, ERROR_ACCESS_DENIED, FILETIME, HANDLE, HWND, LPARAM, RECT,
    };
    use windows::Win32::Graphics::Gdi::{GetDC, GetDeviceCaps, ReleaseDC, LOGPIXELSX};
    use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
    use windows::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, OpenProcessToken, QueryFullProcessImageNameW,
        PROCESS_NAME_WIN32, PROCESS_QUERY_INFORMATION, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetForegroundWindow, GetWindowRect, GetWindowTextLengthW, GetWindowTextW,
        GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, SetForegroundWindow,
        ShowWindow, SW_RESTORE,
    };

    type CachedWindow = (isize, PrivateTarget, String, bool);
    static LAST_NON_SELF_WINDOW: OnceLock<Mutex<Option<CachedWindow>>> = OnceLock::new();

    pub fn is_own_process(pid: u32) -> bool {
        pid == std::process::id()
    }

    struct HandleGuard(HANDLE);
    impl Drop for HandleGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    fn filetime_to_ns(ft: FILETIME) -> u64 {
        let intervals = ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64);
        intervals.saturating_mul(100)
    }

    pub fn get_dpi_scale_for_hwnd(hwnd: HWND) -> f64 {
        unsafe {
            let hdc = GetDC(hwnd);
            if hdc.0.is_null() {
                return 1.0;
            }
            let dpi = GetDeviceCaps(hdc, LOGPIXELSX);
            let _ = ReleaseDC(hwnd, hdc);
            if dpi > 0 {
                (dpi as f64) / 96.0
            } else {
                1.0
            }
        }
    }

    pub fn inspect_hwnd(
        hwnd: HWND,
    ) -> Result<Option<(HWND, PrivateTarget, String, bool)>, DriverError> {
        unsafe {
            if hwnd.0.is_null() || !IsWindow(hwnd).as_bool() {
                return Ok(None);
            }
            let mut pid: u32 = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == 0 {
                return Ok(None);
            }

            let title_len = GetWindowTextLengthW(hwnd);
            let window_title = if title_len > 0 {
                let mut buf = vec![0u16; (title_len as usize) + 2];
                let copied = GetWindowTextW(hwnd, &mut buf);
                OsString::from_wide(&buf[..copied as usize])
                    .to_string_lossy()
                    .to_string()
            } else {
                String::new()
            };

            let handle_res = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)
                .or_else(|_| OpenProcess(PROCESS_QUERY_INFORMATION, false, pid));

            let proc_handle = match handle_res {
                Ok(h) => HandleGuard(h),
                Err(e) => {
                    // ACCESS_DENIED from a standard user process typically indicates an elevated/PPL foreground window.
                    let is_elevated = e.code() == ERROR_ACCESS_DENIED.to_hresult();
                    return Ok(Some((
                        hwnd,
                        PrivateTarget {
                            pid,
                            start_time_ns: 0,
                            app_name: if is_elevated {
                                "ElevatedProcess".to_string()
                            } else {
                                format!("pid_{pid}")
                            },
                        },
                        window_title,
                        is_elevated,
                    )));
                }
            };

            let mut creation = FILETIME::default();
            let mut exit = FILETIME::default();
            let mut kernel = FILETIME::default();
            let mut user = FILETIME::default();
            GetProcessTimes(
                proc_handle.0,
                &mut creation,
                &mut exit,
                &mut kernel,
                &mut user,
            )
            .map_err(|e| DriverError::CaptureFailed(format!("GetProcessTimes failed: {e}")))?;
            let start_time_ns = filetime_to_ns(creation);

            let mut path_buf = vec![0u16; 1024];
            let mut size = path_buf.len() as u32;
            let app_name = if QueryFullProcessImageNameW(
                proc_handle.0,
                PROCESS_NAME_WIN32,
                PWSTR(path_buf.as_mut_ptr()),
                &mut size,
            )
            .is_ok()
            {
                let full = OsString::from_wide(&path_buf[..size as usize])
                    .to_string_lossy()
                    .to_string();
                std::path::Path::new(&full)
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or(full)
            } else {
                format!("pid_{pid}")
            };

            let is_elevated = check_process_elevation(proc_handle.0);

            Ok(Some((
                hwnd,
                PrivateTarget {
                    pid,
                    start_time_ns,
                    app_name,
                },
                window_title,
                is_elevated,
            )))
        }
    }

    pub fn foreground_window_details(
    ) -> Result<Option<(HWND, PrivateTarget, String, bool)>, DriverError> {
        let hwnd = unsafe { GetForegroundWindow() };
        let details = inspect_hwnd(hwnd)?;
        if let Some((h, ref target, ref title, elevated)) = details {
            if !is_own_process(target.pid) {
                let lock = LAST_NON_SELF_WINDOW.get_or_init(|| Mutex::new(None));
                *lock.lock().unwrap() =
                    Some((h.0 as isize, target.clone(), title.clone(), elevated));
            }
        }
        Ok(details)
    }

    pub fn target_or_last_non_self_window(
    ) -> Result<Option<(HWND, PrivateTarget, String, bool)>, DriverError> {
        if let Some(fg) = foreground_window_details()? {
            if !is_own_process(fg.1.pid) {
                return Ok(Some(fg));
            }
        }
        if let Some(lock) = LAST_NON_SELF_WINDOW.get() {
            let cached = lock.lock().unwrap().clone();
            if let Some((raw, expected, _, _)) = cached {
                let hwnd = HWND(raw as *mut std::ffi::c_void);
                if let Some(live) = inspect_hwnd(hwnd)? {
                    if live.1.pid == expected.pid
                        && (expected.start_time_ns == 0
                            || live.1.start_time_ns == expected.start_time_ns)
                    {
                        return Ok(Some(live));
                    }
                }
            }
        }
        Ok(None)
    }

    unsafe extern "system" fn enum_visible_windows_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let list = &mut *(lparam.0 as *mut Vec<HWND>);
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return BOOL(1);
        }
        let mut rect = RECT::default();
        if GetWindowRect(hwnd, &mut rect).is_ok()
            && rect.right > rect.left
            && rect.bottom > rect.top
        {
            list.push(hwnd);
        }
        BOOL(1)
    }

    unsafe extern "system" fn enum_all_visible_windows_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let list = &mut *(lparam.0 as *mut Vec<HWND>);
        if IsWindowVisible(hwnd).as_bool() {
            list.push(hwnd);
        }
        BOOL(1)
    }

    fn collect_visible_hwnds() -> Vec<HWND> {
        let mut hwnds: Vec<HWND> = Vec::new();
        unsafe {
            let ptr = &mut hwnds as *mut Vec<HWND> as isize;
            let _ = EnumWindows(Some(enum_visible_windows_proc), LPARAM(ptr));
        }
        hwnds
    }

    fn collect_top_level_windows() -> Vec<HWND> {
        let mut hwnds: Vec<HWND> = Vec::new();
        unsafe {
            let ptr = &mut hwnds as *mut Vec<HWND> as isize;
            let _ = EnumWindows(Some(enum_all_visible_windows_proc), LPARAM(ptr));
        }
        hwnds
    }

    pub fn focus_window_by_name(
        query: &str,
    ) -> Result<Option<(HWND, PrivateTarget, String, bool)>, DriverError> {
        let q = query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return Ok(None);
        }

        let mut title_match: Option<(HWND, PrivateTarget, String, bool)> = None;
        let mut proc_match: Option<(HWND, PrivateTarget, String, bool)> = None;

        for hwnd in collect_top_level_windows() {
            let Ok(Some((_, target, title, elevated))) = inspect_hwnd(hwnd) else {
                continue;
            };
            if is_own_process(target.pid) {
                continue;
            }
            let app_base = target
                .app_name
                .trim_end_matches(".exe")
                .to_ascii_lowercase();
            let title_lc = title.to_ascii_lowercase();

            if app_base == q {
                proc_match = Some((hwnd, target, title, elevated));
                break;
            }
            if proc_match.is_none()
                && !app_base.is_empty()
                && (app_base.contains(&q) || q.contains(&app_base))
            {
                proc_match = Some((hwnd, target, title, elevated));
            } else if title_match.is_none() && !title_lc.is_empty() && title_lc.contains(&q) {
                title_match = Some((hwnd, target, title, elevated));
            }
        }

        let chosen = proc_match.or(title_match);
        if let Some((hwnd, ref target, ref title, elevated)) = chosen {
            let lock = LAST_NON_SELF_WINDOW.get_or_init(|| Mutex::new(None));
            *lock.lock().unwrap() =
                Some((hwnd.0 as isize, target.clone(), title.clone(), elevated));
            unsafe {
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                }
                let _ = SetForegroundWindow(hwnd);
            }
        }
        Ok(chosen)
    }

    pub fn list_running_apps() -> Result<Vec<PrivateTarget>, DriverError> {
        let mut seen: HashSet<(u32, u64)> = HashSet::new();
        let mut targets = Vec::new();
        for hwnd in collect_visible_hwnds() {
            let Ok(Some((_, target, title, _))) = inspect_hwnd(hwnd) else {
                continue;
            };
            if is_own_process(target.pid) || title.trim().is_empty() {
                continue;
            }
            if seen.insert((target.pid, target.start_time_ns)) {
                targets.push(target);
                if targets.len() >= 50 {
                    break;
                }
            }
        }
        Ok(targets)
    }

    fn target_matches(expected: &PrivateTarget, actual: &PrivateTarget) -> bool {
        if expected.pid != actual.pid {
            return false;
        }
        if expected.start_time_ns != 0
            && actual.start_time_ns != 0
            && expected.start_time_ns != actual.start_time_ns
        {
            return false;
        }
        true
    }

    pub fn find_window_for_target(
        expected: &PrivateTarget,
    ) -> Result<Option<(HWND, PrivateTarget, String, bool)>, DriverError> {
        if let Some(fg) = foreground_window_details()? {
            if target_matches(expected, &fg.1) {
                return Ok(Some(fg));
            }
        }
        if let Some(lock) = LAST_NON_SELF_WINDOW.get() {
            let cached = lock.lock().unwrap().clone();
            if let Some((raw, _, _, _)) = cached {
                let hwnd = HWND(raw as *mut std::ffi::c_void);
                if let Some(live) = inspect_hwnd(hwnd)? {
                    if target_matches(expected, &live.1) {
                        return Ok(Some(live));
                    }
                }
            }
        }
        for hwnd in collect_visible_hwnds() {
            if let Ok(Some(live)) = inspect_hwnd(hwnd) {
                if target_matches(expected, &live.1) {
                    return Ok(Some(live));
                }
            }
        }
        Ok(None)
    }

    pub fn visible_window_rects_for_pid(pid: u32) -> Vec<(i32, i32, i32, i32)> {
        let mut rects = Vec::new();
        for hwnd in collect_visible_hwnds() {
            let mut win_pid: u32 = 0;
            unsafe {
                GetWindowThreadProcessId(hwnd, Some(&mut win_pid));
            }
            if win_pid == pid {
                let mut rect = RECT::default();
                if unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok()
                    && rect.right > rect.left
                    && rect.bottom > rect.top
                {
                    rects.push((rect.left, rect.top, rect.right, rect.bottom));
                }
            }
        }
        rects
    }

    fn check_process_elevation(proc_handle: HANDLE) -> bool {
        unsafe {
            let mut token = HANDLE::default();
            if OpenProcessToken(proc_handle, TOKEN_QUERY, &mut token).is_err() {
                return false;
            }
            let _token_guard = HandleGuard(token);
            let mut elevation = TOKEN_ELEVATION::default();
            let mut returned_len = 0u32;
            let ok = GetTokenInformation(
                token,
                TokenElevation,
                Some(&mut elevation as *mut TOKEN_ELEVATION as *mut std::ffi::c_void),
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut returned_len,
            );
            ok.is_ok() && elevation.TokenIsElevated != 0
        }
    }

    pub fn is_elevated_admin_foreground() -> Result<bool, DriverError> {
        Ok(foreground_window_details()?
            .map(|(_, _, _, elevated)| elevated)
            .unwrap_or(false))
    }

    pub fn active_app_identity() -> Result<Option<PrivateTarget>, DriverError> {
        Ok(foreground_window_details()?.map(|(_, target, _, _)| target))
    }
}

#[cfg(target_os = "windows")]
pub use imp::*;

#[cfg(not(target_os = "windows"))]
pub fn is_elevated_admin_foreground() -> Result<bool, DriverError> {
    Err(DriverError::PlatformUnavailable(
        "Windows process module unavailable on this OS".to_string(),
    ))
}

#[cfg(not(target_os = "windows"))]
pub fn active_app_identity() -> Result<Option<PrivateTarget>, DriverError> {
    Err(DriverError::PlatformUnavailable(
        "Windows process module unavailable on this OS".to_string(),
    ))
}

#[cfg(not(target_os = "windows"))]
pub fn is_own_process(pid: u32) -> bool {
    pid == std::process::id()
}

#[cfg(not(target_os = "windows"))]
pub fn list_running_apps() -> Result<Vec<PrivateTarget>, DriverError> {
    Ok(Vec::new())
}

#[cfg(not(target_os = "windows"))]
pub fn visible_window_rects_for_pid(_pid: u32) -> Vec<(i32, i32, i32, i32)> {
    Vec::new()
}
