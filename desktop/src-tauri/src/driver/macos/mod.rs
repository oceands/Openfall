pub mod ax;
pub mod capture;
pub mod input;
pub mod process;

use crate::driver::capture::CapturePipeline;
use crate::driver::{ActionOutcome, DriverError, OsDriver, PerceptionSnapshot, PrivateTarget};
#[cfg(target_os = "macos")]
use crate::driver::{check_target_match, filter_and_tag_a11y_elements};
use crate::protocol::{A11yElement, CommandAction, ExecutionMode, PerceptionScope};
#[cfg(target_os = "macos")]
use crate::protocol::{CommandKind, PerceptionA11yTreePayload, PerceptionFrameMetaPayload};
use std::sync::atomic::AtomicU64;
#[cfg(target_os = "macos")]
use std::sync::atomic::Ordering;
use std::sync::Mutex;

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub struct MacosDriver {
    frame_seq: AtomicU64,
    pipeline: Mutex<CapturePipeline>,
    latest_elements: Mutex<Vec<A11yElement>>,
    last_screen_dims: Mutex<Option<(u32, u32, u32, u32)>>,
}

impl Default for MacosDriver {
    fn default() -> Self {
        Self::new()
    }
}

impl MacosDriver {
    pub fn new() -> Self {
        Self {
            frame_seq: AtomicU64::new(0),
            pipeline: Mutex::new(CapturePipeline::new()),
            latest_elements: Mutex::new(Vec::new()),
            last_screen_dims: Mutex::new(None),
        }
    }
}

#[cfg(target_os = "macos")]
impl OsDriver for MacosDriver {
    fn reset_capture(&self) {
        *self.pipeline.lock().unwrap() = CapturePipeline::new();
    }

    fn capture_background_perception(&self, scope:PerceptionScope, target:&PrivateTarget)->Result<PerceptionSnapshot,DriverError>{
        if process::proc_start_time_ns(target.pid)?!=target.start_time_ns {return Err(DriverError::TargetMismatch{expected:target.app_name.clone(),actual:"The app restarted".into()});}
        if process::is_process_elevated(target.pid)? {return Err(DriverError::ActionFailed("That app is elevated.".into()));}
        let elements=filter_and_tag_a11y_elements(ax::walk_ax_tree(target.pid)?);
        *self.latest_elements.lock().unwrap()=elements.clone();
        let seq=self.frame_seq.fetch_add(1,Ordering::SeqCst);
        Ok(PerceptionSnapshot{frame_meta:PerceptionFrameMetaPayload{frame_seq:seq,width:1,height:1,scope,app_pid:Some(target.pid),app_start_time_ns:Some(target.start_time_ns),app_name:Some(target.app_name.clone()),is_elevated_admin:false,frame_hash:format!("ax-{seq}"),changed_regions:None,filtered_animated_banner:false},jpeg_bytes:None,a11y_tree:Some(PerceptionA11yTreePayload{frame_seq:seq,app_pid:target.pid,app_start_time_ns:target.start_time_ns,app_name:target.app_name.clone(),window_title:target.app_name.clone(),is_elevated_admin:false,elements})})
    }

    fn capture_perception(
        &self,
        scope: PerceptionScope,
        target: Option<&PrivateTarget>,
    ) -> Result<PerceptionSnapshot, DriverError> {
        let active = process::active_window_and_target()?;
        let actual_target = active.as_ref().map(|(t, _)| t);

        if scope == PerceptionScope::PrivateApp {
            let expected = target.ok_or_else(|| DriverError::TargetMismatch {
                expected: "<required private target>".to_string(),
                actual: "<none>".to_string(),
            })?;
            check_target_match(expected, actual_target)?;
        }

        let seq = self.frame_seq.fetch_add(1, Ordering::SeqCst);
        let is_elevated = process::is_elevated_admin_foreground().unwrap_or(false);

        if scope == PerceptionScope::FullscreenPixels {
            let (w, h, rgba) = capture::capture_screen_rgba()?;
            let processed = self.pipeline.lock().unwrap().process_rgba(w, h, &rgba)?;
            *self.last_screen_dims.lock().unwrap() = Some((w, h, processed.width, processed.height));
            let a11y_tree = active.as_ref().and_then(|(target, title)| {
                let elements = filter_and_tag_a11y_elements(ax::walk_ax_tree(target.pid).ok()?);
                Some(PerceptionA11yTreePayload {
                    frame_seq: seq, app_pid: target.pid, app_start_time_ns: target.start_time_ns,
                    app_name: target.app_name.clone(), window_title: title.clone(),
                    is_elevated_admin: is_elevated, elements,
                })
            });
            *self.latest_elements.lock().unwrap() = a11y_tree.as_ref().map(|tree|tree.elements.clone()).unwrap_or_default();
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

        let (fg_target, window_title) = active.ok_or_else(|| DriverError::TargetMismatch {
            expected: target.map(|t| t.app_name.clone()).unwrap_or_default(),
            actual: "<no frontmost window>".to_string(),
        })?;
        let pid = fg_target.pid;

        // Parallel window-isolated ScreenCaptureKit capture + AXUIElement walk in Private mode (`std::thread::scope`)
        let (frame_res, ax_res) = std::thread::scope(|s| {
            let frame_handle = s.spawn(|| {
                let (w, h, rgba) = capture::capture_window_rgba(pid)?;
                self.pipeline.lock().unwrap().process_rgba(w, h, &rgba)
            });
            let ax_handle = s.spawn(|| ax::walk_ax_tree(pid));
            (frame_handle.join(), ax_handle.join())
        });

        let processed = frame_res
            .map_err(|_| DriverError::CaptureFailed("macOS frame thread panicked".into()))??;
        let raw_elements = ax_res
            .map_err(|_| DriverError::CaptureFailed("macOS AX thread panicked".into()))??;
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
        let actual = process::active_app_identity()?;
        if let Some(expected) = target {
            if mode==ExecutionMode::Background {
                if process::proc_start_time_ns(expected.pid)?!=expected.start_time_ns{return Err(DriverError::TargetMismatch{expected:expected.app_name.clone(),actual:"The app restarted".into()});}
                if process::is_process_elevated(expected.pid)? {return Err(DriverError::ActionFailed("That app is elevated.".into()));}
            } else { check_target_match(expected, actual.as_ref())?; }
        }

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
            return Ok(ActionOutcome {
                executed: false,
                message: format!("dry_run simulated {:?}", cmd.kind),
                human_takeover: false,
            });
        }

        if cmd.kind == CommandKind::OpenApp {
            if let Some(app) = &cmd.app_name {
                let mut launch=std::process::Command::new("open");
                if app.starts_with("https://"){launch.arg(app);}else{launch.args(["-a",app]);}
                if mode==ExecutionMode::Background&&!app.starts_with("https://"){launch.arg("-g");}
                let status = launch.status()
                    .map_err(|e| DriverError::ActionFailed(format!("open -a failed: {e}")))?;
                if !status.success() { return Err(DriverError::ActionFailed(format!("Could not launch {app}"))); }
                return Ok(ActionOutcome { executed: true, message: format!("launched app {app}"), human_takeover: false });
            }
        }

        if mode == ExecutionMode::Background {
            if cmd.kind == CommandKind::Shell {
                if let Some(shell_cmd) = &cmd.command {
                    let out = std::process::Command::new("sh")
                        .args(["-c", shell_cmd])
                        .output()
                        .map_err(|e| DriverError::ActionFailed(format!("sh -c failed: {e}")))?;
                    return Ok(ActionOutcome {
                        executed: out.status.success(),
                        message: format!("shell exit {:?}", out.status.code()),
                        human_takeover: false,
                    });
                }
            }

            let pid = target.map(|t|t.pid).or_else(||actual.map(|t|t.pid))
                .ok_or_else(|| DriverError::ActionFailed("no active app for Background AX".into()))?;
            return ax::execute_background_ax(pid, cmd);
        }

        let resolved_xy = if let (Some(x), Some(y)) = (cmd.x, cmd.y) {
            if cmd.target_tag.is_none() {
                if let Some((width, height, frame_width, frame_height)) = *self.last_screen_dims.lock().unwrap() {
                    Some((x * f64::from(width) / f64::from(frame_width), y * f64::from(height) / f64::from(frame_height)))
                } else { Some((x, y)) }
            } else { Some((x, y)) }
        } else if let Some(tag) = &cmd.target_tag {
            let guard = self.latest_elements.lock().unwrap();
            guard
                .iter()
                .find(|el| &el.tag == tag)
                .map(|el| (el.bounds.x + el.bounds.w / 2.0, el.bounds.y + el.bounds.h / 2.0))
        } else {
            None
        };

        input::execute_drive_cgevent(cmd, resolved_xy)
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
}

#[cfg(not(target_os = "macos"))]
impl OsDriver for MacosDriver {
    fn reset_capture(&self) {
        *self.pipeline.lock().unwrap() = CapturePipeline::new();
    }

    fn capture_perception(
        &self,
        _scope: PerceptionScope,
        _target: Option<&PrivateTarget>,
    ) -> Result<PerceptionSnapshot, DriverError> {
        Err(DriverError::PlatformUnavailable(
            "MacosDriver only available on macOS".to_string(),
        ))
    }

    fn execute_action(
        &self,
        _mode: ExecutionMode,
        _cmd: &CommandAction,
        _target: Option<&PrivateTarget>,
    ) -> Result<ActionOutcome, DriverError> {
        Err(DriverError::PlatformUnavailable(
            "MacosDriver only available on macOS".to_string(),
        ))
    }

    fn release_all_held_keys(&self) -> Result<(), DriverError> {
        Err(DriverError::PlatformUnavailable(
            "MacosDriver only available on macOS".to_string(),
        ))
    }

    fn is_elevated_admin_foreground(&self) -> Result<bool, DriverError> {
        Err(DriverError::PlatformUnavailable(
            "MacosDriver only available on macOS".to_string(),
        ))
    }

    fn active_app_identity(&self) -> Result<Option<PrivateTarget>, DriverError> {
        Err(DriverError::PlatformUnavailable(
            "MacosDriver only available on macOS".to_string(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::ax::{filter_ax_candidates, is_ax_password_control, map_ax_role, RawAxNode};
    use super::capture::bgra_stride_to_rgba;
    use super::process::{bsdinfo_start_time_ns, select_frontmost_non_openfall_window, MacWindowCandidate};
    use crate::driver::{check_target_match, PrivateTarget};
    use crate::protocol::Bounds;

    #[test]
    fn test_ax_password_exclusion_and_tagging() {
        assert!(is_ax_password_control("AXSecureTextField", None));
        assert!(is_ax_password_control("AXTextField", Some("AXSecureTextField")));
        assert!(!is_ax_password_control("AXTextField", None));

        let nodes = vec![
            RawAxNode {
                role: "AXButton".into(),
                subrole: None,
                title: "Sign In".into(),
                value: None,
                bounds: Bounds { x: 10.0, y: 20.0, w: 80.0, h: 30.0 },
                enabled: true,
                focused: false,
                actions: vec!["AXPress".into()],
            },
            RawAxNode {
                role: "AXSecureTextField".into(),
                subrole: Some("AXSecureTextField".into()),
                title: "Password".into(),
                value: Some("secret123".into()),
                bounds: Bounds { x: 10.0, y: 60.0, w: 120.0, h: 28.0 },
                enabled: true,
                focused: true,
                actions: vec![],
            },
            RawAxNode {
                role: "AXTextField".into(),
                subrole: None,
                title: "Email".into(),
                value: Some("user@example.com".into()),
                bounds: Bounds { x: 10.0, y: 100.0, w: 120.0, h: 28.0 },
                enabled: true,
                focused: false,
                actions: vec![],
            },
        ];

        let filtered = filter_ax_candidates(nodes);
        assert_eq!(filtered.len(), 2);
        assert_eq!(filtered[0].tag, "#1");
        assert_eq!(filtered[0].role, "button");
        assert_eq!(filtered[1].tag, "#2");
        assert_eq!(filtered[1].name, "Email");
        assert!(!filtered.iter().any(|e| e.name == "Password"));
        assert_eq!(map_ax_role("AXButton"), "button");
    }

    #[test]
    fn test_macos_pid_start_time_and_window_selection() {
        let ns = bsdinfo_start_time_ns(12, 345);
        assert_eq!(ns, 12_000_345_000);

        let candidates = vec![
            MacWindowCandidate {
                pid: 100,
                layer: 0,
                owner_name: "Openfall".into(),
                window_name: "Openfall HUD".into(),
                is_onscreen: true,
            },
            MacWindowCandidate {
                pid: 200,
                layer: 25,
                owner_name: "Dock".into(),
                window_name: "".into(),
                is_onscreen: true,
            },
            MacWindowCandidate {
                pid: 300,
                layer: 0,
                owner_name: "TextEdit".into(),
                window_name: "Notes.txt".into(),
                is_onscreen: true,
            },
        ];
        let chosen = select_frontmost_non_openfall_window(&candidates, 100).unwrap();
        assert_eq!(chosen.pid, 300);
        assert_eq!(chosen.owner_name, "TextEdit");

        let expected = PrivateTarget {
            pid: 300,
            start_time_ns: ns,
            app_name: "TextEdit".into(),
        };
        let reused_pid = PrivateTarget {
            pid: 300,
            start_time_ns: ns + 1,
            app_name: "TextEdit".into(),
        };
        assert!(check_target_match(&expected, Some(&expected)).is_ok());
        assert!(check_target_match(&expected, Some(&reused_pid)).is_err());
    }

    #[test]
    fn test_macos_bgra_stride_conversion() {
        // 2x1 image with stride 12 (4 bytes padding per row)
        let src = vec![
            10, 20, 30, 0, // B=10, G=20, R=30
            40, 50, 60, 0, // B=40, G=50, R=60
            99, 99, 99, 99, // padding
        ];
        let rgba = bgra_stride_to_rgba(2, 1, 12, &src).unwrap();
        assert_eq!(rgba, vec![30, 20, 10, 255, 60, 50, 40, 255]);
    }
}
