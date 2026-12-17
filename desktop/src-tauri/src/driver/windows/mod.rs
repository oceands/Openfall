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
        }
    }
}

#[cfg(target_os = "windows")]
impl OsDriver for WindowsDriver {
    fn capture_perception(
        &self,
        scope: PerceptionScope,
        target: Option<&PrivateTarget>,
    ) -> Result<PerceptionSnapshot, DriverError> {
        let seq = self.frame_seq.fetch_add(1, Ordering::SeqCst);

        if scope == PerceptionScope::FullscreenPixels {
            let fg = process::foreground_window_details()?;
            let actual_target = fg.as_ref().map(|(_, t, _, _)| t);
            let (w, h, rgba) = capture::capture_screen_rgba()?;
            let processed = self.pipeline.lock().unwrap().process_rgba(w, h, &rgba)?;
            let is_elevated = fg.as_ref().map(|(_, _, _, e)| *e).unwrap_or(false);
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
                a11y_tree: None,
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
            let frame_handle = s.spawn(|| {
                let (w, h, mut rgba) = capture::capture_screen_rgba()?;
                capture::mask_rgba_outside_rects(w, h, &mut rgba, &visible_rects);
                self.pipeline.lock().unwrap().process_rgba(w, h, &rgba)
            });
            let uia_handle = s.spawn(|| {
                let h = ::windows::Win32::Foundation::HWND(hwnd_raw as *mut std::ffi::c_void);
                uia::walk_foreground_tree(h, scale_factor)
            });
            (frame_handle.join(), uia_handle.join())
        });

        let processed = frame_res
            .map_err(|_| DriverError::CaptureFailed("Windows frame thread panicked".into()))??;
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
                CommandKind::Wait | CommandKind::Say | CommandKind::Done | CommandKind::Abort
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

        if mode == ExecutionMode::Background {
            let resolved_target = if let Some(expected) = target {
                let resolved = process::find_window_for_target(expected)?;
                check_target_match(expected, resolved.as_ref().map(|(_, t, _, _)| t))?;
                resolved
            } else {
                process::target_or_last_non_self_window()?
            };

            if matches!(cmd.kind, CommandKind::Shell | CommandKind::OpenApp) {
                if cmd.kind == CommandKind::OpenApp {
                    if let Some(app) = &cmd.app_name {
                        std::process::Command::new("cmd")
                            .args(["/C", "start", "", app])
                            .spawn()
                            .map_err(|e| DriverError::ActionFailed(format!("open_app failed: {e}")))?;
                        return Ok(ActionOutcome {
                            executed: true,
                            message: format!("launched app {app}"),
                            human_takeover: false,
                        });
                    }
                }
                if cmd.kind == CommandKind::Shell {
                    if let Some(shell_cmd) = &cmd.command {
                        let out = std::process::Command::new("cmd")
                            .args(["/C", shell_cmd])
                            .output()
                            .map_err(|e| DriverError::ActionFailed(format!("shell failed: {e}")))?;
                        return Ok(ActionOutcome {
                            executed: out.status.success(),
                            message: format!("shell exit {:?}", out.status.code()),
                            human_takeover: false,
                        });
                    }
                }
            }

            let (hwnd, _, _, _) = resolved_target.ok_or_else(|| {
                DriverError::ActionFailed("no non-self target window for Background UIA".into())
            })?;
            let scale = process::get_dpi_scale_for_hwnd(hwnd);
            return uia::execute_background_uia(hwnd, cmd, scale);
        }

        let fg = process::foreground_window_details()?;
        if let Some(expected) = target {
            let actual = fg.as_ref().map(|(_, t, _, _)| t);
            check_target_match(expected, actual)?;
        }

        // Drive mode
        let scale = fg
            .as_ref()
            .map(|(h, _, _, _)| process::get_dpi_scale_for_hwnd(*h))
            .unwrap_or(1.0);
        let resolved_xy = if let (Some(x), Some(y)) = (cmd.x, cmd.y) {
            Some((x, y))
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
        process::active_app_identity()
    }

    fn list_running_apps(&self) -> Result<Vec<PrivateTarget>, DriverError> {
        process::list_running_apps()
    }
}

#[cfg(not(target_os = "windows"))]
impl OsDriver for WindowsDriver {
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
