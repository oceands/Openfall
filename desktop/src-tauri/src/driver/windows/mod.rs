pub mod capture;
pub mod input;
pub mod process;
pub mod uia;

use crate::driver::capture::CapturePipeline;
use crate::driver::{
    check_target_match, filter_and_tag_a11y_elements, ActionOutcome, DriverError, OsDriver,
    PerceptionSnapshot, PrivateTarget,
};
use crate::protocol::{
    A11yElement, CommandAction, CommandKind, ExecutionMode, PerceptionA11yTreePayload,
    PerceptionFrameMetaPayload, PerceptionScope,
};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

pub struct WindowsDriver {
    frame_seq: AtomicU64,
    pipeline: Mutex<CapturePipeline>,
    latest_elements: Mutex<Vec<A11yElement>>,
    last_capture_dims: Mutex<Option<(u32, u32, u32, u32)>>,
    background_window: Mutex<Option<(PrivateTarget,isize)>>,
}

impl Default for WindowsDriver {
    fn default() -> Self {
        Self::new()
    }
}

impl WindowsDriver {
    pub fn new() -> Self {
        Self {
            frame_seq: AtomicU64::new(0),
            pipeline: Mutex::new(CapturePipeline::new()),
            latest_elements: Mutex::new(Vec::new()),
            last_capture_dims: Mutex::new(None),
            background_window: Mutex::new(None),
        }
    }
}

#[cfg(target_os="windows")]
impl WindowsDriver {
    fn background_window(&self, expected:&PrivateTarget)->Result<Option<(windows::Win32::Foundation::HWND,PrivateTarget,String,bool)>,DriverError>{
        let mut bound=self.background_window.lock().unwrap();
        if let Some((target,raw))=bound.as_ref().filter(|(target,_)|target.pid==expected.pid && target.start_time_ns==expected.start_time_ns){
            let hwnd=windows::Win32::Foundation::HWND(*raw as *mut std::ffi::c_void);
            let live=process::inspect_hwnd(hwnd)?;
            check_target_match(target,live.as_ref().map(|(_,target,_,_)|target))?;
            if unsafe { windows::Win32::UI::WindowsAndMessaging::IsIconic(hwnd).as_bool() } { return Err(DriverError::ActionFailed("The target window is minimized. Restore it to continue.".into())); }
            return Ok(live);
        }
        let resolved=process::find_window_for_target(expected)?;
        if let Some((hwnd,target,_,_))=&resolved { *bound=Some((target.clone(),hwnd.0 as isize)); }
        Ok(resolved)
    }
}

#[cfg(target_os = "windows")]
fn resolve_windows_app_launch_target(app: &str) -> &str {
    match app.trim().to_ascii_lowercase().as_str() {
        "whatsapp" | "whatsapp desktop" => "whatsapp:",
        "spotify" => "spotify:",
        "discord" => "discord:",
        "telegram" => "tg:",
        "settings" | "windows settings" => "ms-settings:",
        "store" | "microsoft store" => "ms-windows-store:",
        "calculator" | "calc" => "calc.exe",
        "notepad" => "notepad.exe",
        "chrome" | "google chrome" => "chrome.exe",
        "edge" | "microsoft edge" => "msedge.exe",
        "explorer" | "file explorer" => "explorer.exe",
        "paint" => "mspaint.exe",
        _ => app.trim(),
    }
}

#[cfg(target_os = "windows")]
pub(crate) fn run_windows_open_app(app: &str) -> Result<ActionOutcome, DriverError> {
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let trimmed = app.trim();
    if trimmed.is_empty() {
        return Err(DriverError::ActionFailed("open_app missing app_name".into()));
    }

    if !trimmed.contains("://") && !trimmed.ends_with(':') {
        if let Ok(Some((_, target, title, _))) = process::focus_window_by_name(trimmed) {
            return Ok(ActionOutcome {
                executed: true,
                message: format!("focused running app {} ({})", target.app_name, title),
                human_takeover: false,
            });
        }
    }

    let launch_target = resolve_windows_app_launch_target(trimmed);
    let target: Vec<u16> = launch_target.encode_utf16().chain(Some(0)).collect();
    let result = unsafe { ShellExecuteW(None, PCWSTR::null(), PCWSTR(target.as_ptr()), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
    if result.0 as isize <= 32 {
        return Err(DriverError::ActionFailed(format!("Could not launch app {launch_target}")));
    }

    Ok(ActionOutcome {
        executed: true,
        message: format!("launched app {launch_target}"),
        human_takeover: false,
    })
}

#[cfg(target_os = "windows")]
fn focus_or_open_window(app: &str) -> Result<ActionOutcome, DriverError> {
    if let Some((_, target, title, _)) = process::focus_window_by_name(app)? {
        return Ok(ActionOutcome {
            executed: true,
            message: format!("focused window {} ({})", target.app_name, title),
            human_takeover: false,
        });
    }
    run_windows_open_app(app)
}

#[cfg(target_os = "windows")]
impl OsDriver for WindowsDriver {
    fn reset_capture(&self) {
        *self.pipeline.lock().unwrap() = CapturePipeline::new();
    }
    fn reset_background_target(&self) { *self.background_window.lock().unwrap()=None; }

    fn capture_background_perception(&self, scope: PerceptionScope, expected: &PrivateTarget) -> Result<PerceptionSnapshot, DriverError> {
        let resolved = self.background_window(expected)?;
        check_target_match(expected,resolved.as_ref().map(|(_,target,_,_)|target))?;
        let (hwnd,target,title,elevated)=resolved.ok_or_else(||DriverError::CaptureFailed("The target window is unavailable or minimized.".into()))?;
        if elevated { return Err(DriverError::ActionFailed("That window is elevated.".into())); }
        let elements=filter_and_tag_a11y_elements(uia::walk_foreground_tree(hwnd,process::get_dpi_scale_for_hwnd(hwnd))?);
        *self.latest_elements.lock().unwrap()=elements.clone();
        let seq=self.frame_seq.fetch_add(1,Ordering::SeqCst);
        Ok(PerceptionSnapshot {frame_meta:PerceptionFrameMetaPayload{frame_seq:seq,width:1,height:1,scope,app_pid:Some(target.pid),app_start_time_ns:Some(target.start_time_ns),app_name:Some(target.app_name.clone()),is_elevated_admin:false,frame_hash:format!("ax-{seq}"),changed_regions:None,filtered_animated_banner:false},jpeg_bytes:None,a11y_tree:Some(PerceptionA11yTreePayload{frame_seq:seq,app_pid:target.pid,app_start_time_ns:target.start_time_ns,app_name:target.app_name,window_title:title,is_elevated_admin:false,elements})})
    }

    fn capture_perception(
        &self,
        scope: PerceptionScope,
        target: Option<&PrivateTarget>,
    ) -> Result<PerceptionSnapshot, DriverError> {
        let seq = self.frame_seq.fetch_add(1, Ordering::SeqCst);

        if scope == PerceptionScope::FullscreenPixels {
            let active_win = process::target_or_last_non_self_window()?
                .or(process::foreground_window_details()?);
            let actual_target = active_win.as_ref().map(|(_, t, _, _)| t);
            let is_elevated = active_win.as_ref().map(|(_, _, _, e)| *e).unwrap_or(false);
            let uia_target = active_win.as_ref().and_then(|(hwnd, _, _, elevated)| {
                if *elevated {
                    None
                } else {
                    Some((hwnd.0 as isize, process::get_dpi_scale_for_hwnd(*hwnd)))
                }
            });

            let (frame_res, uia_res) = std::thread::scope(|s| {
                let frame_handle = s.spawn(|| -> Result<(u32, u32, crate::driver::capture::ProcessedFrame), DriverError> {
                    let (w, h, rgba) = capture::capture_screen_rgba()?;
                    let processed = self.pipeline.lock().unwrap().process_rgba(w, h, &rgba)?;
                    Ok((w, h, processed))
                });
                let uia_handle = s.spawn(|| {
                    let Some((hwnd_raw, scale_factor)) = uia_target else {
                        return Ok(Vec::new());
                    };
                    let h = ::windows::Win32::Foundation::HWND(hwnd_raw as *mut std::ffi::c_void);
                    uia::walk_foreground_tree(h, scale_factor)
                });
                (frame_handle.join(), uia_handle.join())
            });

            let (w, h, processed) = frame_res
                .map_err(|_| DriverError::CaptureFailed("Windows frame thread panicked".into()))??;
            *self.last_capture_dims.lock().unwrap() =
                Some((w, h, processed.width, processed.height));

            let a11y_tree = match (uia_res, active_win.as_ref()) {
                (Ok(Ok(raw_elements)), Some((_, fg_target, window_title, elevated)))
                    if !raw_elements.is_empty() =>
                {
                    let elements = filter_and_tag_a11y_elements(raw_elements);
                    if elements.is_empty() {
                        None
                    } else {
                        *self.latest_elements.lock().unwrap() = elements.clone();
                        Some(PerceptionA11yTreePayload {
                            frame_seq: seq,
                            app_pid: fg_target.pid,
                            app_start_time_ns: fg_target.start_time_ns,
                            app_name: fg_target.app_name.clone(),
                            window_title: window_title.clone(),
                            is_elevated_admin: *elevated,
                            elements,
                        })
                    }
                }
                _ => None,
            };

            return Ok(PerceptionSnapshot {
                frame_meta: PerceptionFrameMetaPayload {
                    frame_seq: seq,
                    width: processed.width,
                    height: processed.height,
                    scope,
                    app_pid: actual_target.map(|t| t.pid),
                    app_start_time_ns: actual_target.map(|t| t.start_time_ns),
                    app_name: actual_target.map(|t| t.app_name.clone()),
                    is_elevated_admin: is_elevated,
                    frame_hash: processed.frame_hash,
                    changed_regions: if processed.changed_regions.is_empty() {
                        None
                    } else {
                        Some(processed.changed_regions)
                    },
                    filtered_animated_banner: processed.filtered_animated_banner,
                },
                jpeg_bytes: processed.jpeg_bytes,
                a11y_tree,
            });
        }

        let expected = target.ok_or_else(|| DriverError::TargetMismatch {
            expected: "<required private target>".to_string(),
            actual: "<none>".to_string(),
        })?;
        let resolved = process::find_window_for_target(expected)?;
        check_target_match(expected, resolved.as_ref().map(|(_, t, _, _)| t))?;
        let (hwnd, fg_target, window_title, is_elevated) =
            resolved.ok_or_else(|| DriverError::TargetMismatch {
                expected: expected.app_name.clone(),
                actual: "<target window not found>".to_string(),
            })?;
        let visible_rects = process::visible_window_rects_for_pid(fg_target.pid);
        if visible_rects.is_empty() {
            return Err(DriverError::CaptureFailed(
                "private target has no visible windows to mask".to_string(),
            ));
        }
        let scale_factor = process::get_dpi_scale_for_hwnd(hwnd);

        // Parallel screen capture (strictly masked to target rects) + UIA walk in Private mode (`std::thread::scope`).
        // Note: `HWND` is `*mut c_void` (not Sync), so pass raw pointer value as `isize`.
        let hwnd_raw = hwnd.0 as isize;
        let (frame_res, uia_res) = std::thread::scope(|s| {
            let frame_handle = s.spawn(|| -> Result<(u32, u32, crate::driver::capture::ProcessedFrame), DriverError> {
                let (w, h, mut rgba) = capture::capture_screen_rgba()?;
                capture::mask_rgba_outside_rects(w, h, &mut rgba, &visible_rects);
                let processed = self.pipeline.lock().unwrap().process_rgba(w, h, &rgba)?;
                Ok((w, h, processed))
            });
            let uia_handle = s.spawn(|| {
                let h = ::windows::Win32::Foundation::HWND(hwnd_raw as *mut std::ffi::c_void);
                uia::walk_foreground_tree(h, scale_factor)
            });
            (frame_handle.join(), uia_handle.join())
        });

        let (raw_w, raw_h, processed) = frame_res
            .map_err(|_| DriverError::CaptureFailed("Windows frame thread panicked".into()))??;
        *self.last_capture_dims.lock().unwrap() =
            Some((raw_w, raw_h, processed.width, processed.height));
        let raw_elements = uia_res
            .map_err(|_| DriverError::CaptureFailed("Windows UIA thread panicked".into()))??;
        let elements = filter_and_tag_a11y_elements(raw_elements);
        *self.latest_elements.lock().unwrap() = elements.clone();

        Ok(PerceptionSnapshot {
            frame_meta: PerceptionFrameMetaPayload {
                frame_seq: seq,
                width: processed.width,
                height: processed.height,
                scope,
                app_pid: Some(fg_target.pid),
                app_start_time_ns: Some(fg_target.start_time_ns),
                app_name: Some(fg_target.app_name.clone()),
                is_elevated_admin: is_elevated,
                frame_hash: processed.frame_hash,
                changed_regions: if processed.changed_regions.is_empty() {
                    None
                } else {
                    Some(processed.changed_regions)
                },
                filtered_animated_banner: processed.filtered_animated_banner,
            },
            jpeg_bytes: processed.jpeg_bytes,
            a11y_tree: Some(PerceptionA11yTreePayload {
                frame_seq: seq,
                app_pid: fg_target.pid,
                app_start_time_ns: fg_target.start_time_ns,
                app_name: fg_target.app_name,
                window_title,
                is_elevated_admin: is_elevated,
                elements,
            }),
        })
    }

    fn execute_action(
        &self,
        mode: ExecutionMode,
        cmd: &CommandAction,
        target: Option<&PrivateTarget>,
    ) -> Result<ActionOutcome, DriverError> {
        if mode == ExecutionMode::Guide
            && !matches!(
                cmd.kind,
                CommandKind::Wait
            )
        {
            return Err(DriverError::UnsupportedMode(
                "guide mode refuses mutating actions".to_string(),
            ));
        }

        if mode == ExecutionMode::DryRun {
            if let Some(expected) = target {
                let resolved = process::find_window_for_target(expected)?;
                check_target_match(expected, resolved.as_ref().map(|(_, t, _, _)| t))?;
            }
            return Ok(ActionOutcome {
                executed: false,
                message: format!("dry_run simulated {:?}", cmd.kind),
                human_takeover: false,
            });
        }

        if mode == ExecutionMode::Drive && cmd.kind == CommandKind::OpenApp {
            if let Some(expected) = target {
                let current = process::foreground_window_details()?;
                check_target_match(expected, current.as_ref().map(|(_, t, _, _)| t))?;
            }
            if let Some(app) = cmd.app_name.as_deref() { return run_windows_open_app(app); }
        }

        if mode == ExecutionMode::Background {
            if cmd.kind == CommandKind::OpenApp {
                if let Some(app)=cmd.app_name.as_deref(){
                    if !app.contains("://") && process::list_running_apps()?.iter().any(|target|crate::driver::app_identity_matches(app,&target.app_name)) {
                        return Ok(ActionOutcome{executed:true,message:format!("Opened existing {app} window"),human_takeover:false});
                    }
                    return run_windows_open_app(app);
                }
            }
            let resolved_target = if let Some(expected) = target {
                let resolved = self.background_window(expected)?;
                check_target_match(expected, resolved.as_ref().map(|(_, t, _, _)| t))?;
                resolved
            } else {
                process::target_or_last_non_self_window()?
            };

            if cmd.kind == CommandKind::Focus && cmd.target_tag.is_none() { return Err(DriverError::UnsupportedMode("Open the application without switching your foreground window, or use Drive for focus.".into())); }

            let (hwnd, _, _, _) = resolved_target.ok_or_else(|| {
                DriverError::ActionFailed("no non-self target window for Background UIA".into())
            })?;
            // Some accessibility providers activate their own window when invoked.
            // Restore the previously focused window only if no human input intervened.
            use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
            use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, IsIconic, IsWindowVisible, SetForegroundWindow};
            let previous = process::foreground_window_details()?.filter(|(window, _, _, _)| *window != hwnd);
            let last_input = || {
                let mut info = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
                unsafe { GetLastInputInfo(&mut info).as_bool().then_some(info.dwTime) }
            };
            let before_input = last_input();
            let scale = process::get_dpi_scale_for_hwnd(hwnd);
            let mut result = uia::execute_background_uia(hwnd, cmd, scale);
            if let (Some((previous_window, previous_target, _, _)), Some(input_tick)) = (previous, before_input) {
                // UIA providers may complete the activation shortly after returning.
                std::thread::sleep(std::time::Duration::from_millis(35));
                let target_is_foreground = unsafe { GetForegroundWindow() == hwnd };
                if target_is_foreground && last_input() == Some(input_tick) {
                    let same_window = process::inspect_hwnd(previous_window).ok().flatten()
                        .is_some_and(|(_, live, _, _)| live.pid == previous_target.pid && live.start_time_ns == previous_target.start_time_ns);
                    let visible = unsafe { IsWindowVisible(previous_window).as_bool() && !IsIconic(previous_window).as_bool() };
                    let restored = same_window && visible && unsafe { SetForegroundWindow(previous_window).as_bool() };
                    if !restored {
                        if let Ok(ref mut outcome) = result { outcome.message.push_str(". The target window requested foreground access."); }
                    }
                }
            }
            return result;
        }

        if cmd.kind == CommandKind::Focus && cmd.target_tag.is_none() {
            if let Some(app) = cmd.app_name.as_deref() {
                return focus_or_open_window(app);
            }
        }

        let fg = process::foreground_window_details()?;
        if let Some(expected) = target {
            let actual = fg.as_ref().map(|(_, t, _, _)| t);
            check_target_match(expected, actual)?;
        }

        // Drive mode: raw `(x, y)` coordinates come from captured-frame pixels (which are
        // already physical pixels possibly downscaled to <= 1920w), whereas UIA `#tag`
        // bounds are in logical DPI pixels.
        let mut scale = fg
            .as_ref()
            .map(|(h, _, _, _)| process::get_dpi_scale_for_hwnd(*h))
            .unwrap_or(1.0);
        let resolved_xy = if let (Some(x), Some(y)) = (cmd.x, cmd.y) {
            if cmd.target_tag.is_none() {
                scale = 1.0;
                if let Some((raw_w, raw_h, proc_w, proc_h)) = *self.last_capture_dims.lock().unwrap() {
                    if proc_w > 0 && proc_h > 0 {
                        Some((
                            x * (f64::from(raw_w) / f64::from(proc_w)),
                            y * (f64::from(raw_h) / f64::from(proc_h)),
                        ))
                    } else {
                        Some((x, y))
                    }
                } else {
                    Some((x, y))
                }
            } else {
                Some((x, y))
            }
        } else if let Some(tag) = &cmd.target_tag {
            let guard = self.latest_elements.lock().unwrap();
            guard
                .iter()
                .find(|el| &el.tag == tag)
                .map(|el| (el.bounds.x + el.bounds.w / 2.0, el.bounds.y + el.bounds.h / 2.0))
        } else {
            None
        };

        input::execute_drive_send_input(cmd, resolved_xy, scale)
    }

    fn release_all_held_keys(&self) -> Result<(), DriverError> {
        input::release_all_held_keys()
    }

    fn is_elevated_admin_foreground(&self) -> Result<bool, DriverError> {
        process::is_elevated_admin_foreground()
    }

    fn active_app_identity(&self) -> Result<Option<PrivateTarget>, DriverError> {
        Ok(process::target_or_last_non_self_window()?.map(|(_,target,_,_)|target))
    }

    fn list_running_apps(&self) -> Result<Vec<PrivateTarget>, DriverError> {
        process::list_running_apps()
    }
}

#[cfg(not(target_os = "windows"))]
impl OsDriver for WindowsDriver {
    fn reset_capture(&self) {
        *self.pipeline.lock().unwrap() = CapturePipeline::new();
    }

    fn capture_perception(
        &self,
        _scope: PerceptionScope,
        _target: Option<&PrivateTarget>,
    ) -> Result<PerceptionSnapshot, DriverError> {
        Err(DriverError::PlatformUnavailable(
            "WindowsDriver only available on Windows".to_string(),
        ))
    }

    fn execute_action(
        &self,
        _mode: ExecutionMode,
        _cmd: &CommandAction,
        _target: Option<&PrivateTarget>,
    ) -> Result<ActionOutcome, DriverError> {
        Err(DriverError::PlatformUnavailable(
            "WindowsDriver only available on Windows".to_string(),
        ))
    }

    fn release_all_held_keys(&self) -> Result<(), DriverError> {
        Err(DriverError::PlatformUnavailable(
            "WindowsDriver only available on Windows".to_string(),
        ))
    }

    fn is_elevated_admin_foreground(&self) -> Result<bool, DriverError> {
        Err(DriverError::PlatformUnavailable(
            "WindowsDriver only available on Windows".to_string(),
        ))
    }

    fn active_app_identity(&self) -> Result<Option<PrivateTarget>, DriverError> {
        Err(DriverError::PlatformUnavailable(
            "WindowsDriver only available on Windows".to_string(),
        ))
    }

    fn list_running_apps(&self) -> Result<Vec<PrivateTarget>, DriverError> {
        Ok(Vec::new())
    }
}
