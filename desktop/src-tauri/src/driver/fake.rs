use crate::driver::capture::CapturePipeline;
use crate::driver::{
    check_target_match, filter_and_tag_a11y_elements, ActionOutcome, DriverError, OsDriver,
    PerceptionSnapshot, PrivateTarget,
};
use crate::protocol::{
    A11yElement, Bounds, CommandAction, CommandKind, ExecutionMode, PerceptionA11yTreePayload,
    PerceptionFrameMetaPayload, PerceptionScope,
};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;

#[derive(Debug)]
pub struct FakeDriver {
    frame_seq: AtomicU64,
    elevated_admin: AtomicBool,
    human_takeover: AtomicBool,
    active_target: Mutex<Option<PrivateTarget>>,
    raw_elements: Mutex<Vec<A11yElement>>,
    held_keys: Mutex<Vec<String>>,
    executed_actions: Mutex<Vec<(ExecutionMode, CommandAction)>>,
    pipeline: Mutex<CapturePipeline>,
    frame_rgba: Mutex<(u32, u32, Vec<u8>)>,
}

impl Default for FakeDriver {
    fn default() -> Self {
        Self::new()
    }
}

impl FakeDriver {
    pub fn new() -> Self {
        let width = 1280u32;
        let height = 720u32;
        let mut rgba = vec![32u8; (width * height * 4) as usize];
        for px in rgba.chunks_exact_mut(4) {
            px[0] = 28;
            px[1] = 34;
            px[2] = 48;
            px[3] = 255;
        }
        let default_target = PrivateTarget {
            pid: 4242,
            start_time_ns: 1_000_000_000,
            app_name: "DemoApp".to_string(),
        };
        let default_elements = vec![
            A11yElement {
                tag: "#1".to_string(),
                role: "button".to_string(),
                name: "Submit".to_string(),
                value: None,
                bounds: Bounds {
                    x: 120.0,
                    y: 220.0,
                    w: 110.0,
                    h: 36.0,
                },
                enabled: true,
                focused: false,
                is_password: false,
                patterns: vec!["invoke".to_string()],
            },
            A11yElement {
                tag: "#2".to_string(),
                role: "textbox".to_string(),
                name: "Notes".to_string(),
                value: Some("hello".to_string()),
                bounds: Bounds {
                    x: 120.0,
                    y: 140.0,
                    w: 240.0,
                    h: 32.0,
                },
                enabled: true,
                focused: true,
                is_password: false,
                patterns: vec!["value".to_string()],
            },
            A11yElement {
                tag: "#3".to_string(),
                role: "textbox".to_string(),
                name: "Master Password".to_string(),
                value: Some("super_secret_should_never_leak".to_string()),
                bounds: Bounds {
                    x: 120.0,
                    y: 300.0,
                    w: 240.0,
                    h: 32.0,
                },
                enabled: true,
                focused: false,
                is_password: true,
                patterns: vec!["value".to_string()],
            },
        ];

        Self {
            frame_seq: AtomicU64::new(0),
            elevated_admin: AtomicBool::new(false),
            human_takeover: AtomicBool::new(false),
            active_target: Mutex::new(Some(default_target)),
            raw_elements: Mutex::new(default_elements),
            held_keys: Mutex::new(Vec::new()),
            executed_actions: Mutex::new(Vec::new()),
            pipeline: Mutex::new(CapturePipeline::new()),
            frame_rgba: Mutex::new((width, height, rgba)),
        }
    }

    pub fn set_elevated_admin(&self, elevated: bool) {
        self.elevated_admin.store(elevated, Ordering::SeqCst);
    }

    pub fn set_human_takeover(&self, takeover: bool) {
        self.human_takeover.store(takeover, Ordering::SeqCst);
    }

    pub fn set_active_target(&self, target: Option<PrivateTarget>) {
        *self.active_target.lock().unwrap() = target;
    }

    pub fn set_raw_elements(&self, elements: Vec<A11yElement>) {
        *self.raw_elements.lock().unwrap() = elements;
    }

    pub fn set_frame_rgba(&self, width: u32, height: u32, rgba: Vec<u8>) {
        *self.frame_rgba.lock().unwrap() = (width, height, rgba);
    }

    pub fn hold_key(&self, key: &str) {
        self.held_keys.lock().unwrap().push(key.to_string());
    }

    pub fn held_keys(&self) -> Vec<String> {
        self.held_keys.lock().unwrap().clone()
    }

    pub fn executed_actions(&self) -> Vec<(ExecutionMode, CommandAction)> {
        self.executed_actions.lock().unwrap().clone()
    }
}

impl OsDriver for FakeDriver {
    fn capture_perception(
        &self,
        scope: PerceptionScope,
        target: Option<&PrivateTarget>,
    ) -> Result<PerceptionSnapshot, DriverError> {
        let actual = self.active_app_identity()?;
        if scope == PerceptionScope::PrivateApp {
            let expected = target.ok_or_else(|| DriverError::TargetMismatch {
                expected: "<required private target>".to_string(),
                actual: "<none>".to_string(),
            })?;
            check_target_match(expected, actual.as_ref())?;
        }

        let seq = self.frame_seq.fetch_add(1, Ordering::SeqCst);
        let is_elevated = self.elevated_admin.load(Ordering::SeqCst);
        let (w, h, rgba) = self.frame_rgba.lock().unwrap().clone();

        if scope == PerceptionScope::FullscreenPixels {
            let processed = self.pipeline.lock().unwrap().process_rgba(w, h, &rgba)?;
            return Ok(PerceptionSnapshot {
                frame_meta: PerceptionFrameMetaPayload {
                    frame_seq: seq,
                    width: processed.width,
                    height: processed.height,
                    scope,
                    app_pid: actual.as_ref().map(|t| t.pid),
                    app_start_time_ns: actual.as_ref().map(|t| t.start_time_ns),
                    app_name: actual.as_ref().map(|t| t.app_name.clone()),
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

        // PrivateApp: capture frame and accessibility tree concurrently.
        let (frame_res, tree_res) = std::thread::scope(|s| {
            let f_handle = s.spawn(|| self.pipeline.lock().unwrap().process_rgba(w, h, &rgba));
            let a_handle = s.spawn(|| {
                let raw = self.raw_elements.lock().unwrap().clone();
                filter_and_tag_a11y_elements(raw)
            });
            (f_handle.join(), a_handle.join())
        });

        let processed = frame_res
            .map_err(|_| DriverError::CaptureFailed("frame thread panicked".to_string()))??;
        let elements = tree_res
            .map_err(|_| DriverError::CaptureFailed("a11y thread panicked".to_string()))?;

        let t = actual.unwrap();
        Ok(PerceptionSnapshot {
            frame_meta: PerceptionFrameMetaPayload {
                frame_seq: seq,
                width: processed.width,
                height: processed.height,
                scope,
                app_pid: Some(t.pid),
                app_start_time_ns: Some(t.start_time_ns),
                app_name: Some(t.app_name.clone()),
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
                app_pid: t.pid,
                app_start_time_ns: t.start_time_ns,
                app_name: t.app_name,
                window_title: "FakeApp Window".to_string(),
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
        if let Some(expected) = target {
            let actual = self.active_app_identity()?;
            check_target_match(expected, actual.as_ref())?;
        }

        if mode == ExecutionMode::Guide
            && !matches!(
                cmd.kind,
                CommandKind::Wait | CommandKind::Say | CommandKind::Done | CommandKind::Abort
            )
        {
            return Err(DriverError::UnsupportedMode(
                "guide mode cannot execute mutating actions".to_string(),
            ));
        }

        if mode == ExecutionMode::DryRun {
            return Ok(ActionOutcome {
                executed: false,
                message: format!("dry_run simulated {:?}", cmd.kind),
                human_takeover: false,
            });
        }

        if mode == ExecutionMode::Drive && self.human_takeover.swap(false, Ordering::SeqCst) {
            return Ok(ActionOutcome {
                executed: false,
                message: "aborted due to human mouse takeover".to_string(),
                human_takeover: true,
            });
        }

        if mode == ExecutionMode::Background {
            if let Some(tag) = &cmd.target_tag {
                let raw = self.raw_elements.lock().unwrap();
                let visible = filter_and_tag_a11y_elements(raw.clone());
                if !visible.iter().any(|e| &e.tag == tag) {
                    return Err(DriverError::ActionFailed(format!(
                        "tag {tag} not found or blocked (password field excluded)"
                    )));
                }
            }
        }

        self.executed_actions
            .lock()
            .unwrap()
            .push((mode, cmd.clone()));

        Ok(ActionOutcome {
            executed: true,
            message: format!("executed {:?} in {:?} mode", cmd.kind, mode),
            human_takeover: false,
        })
    }

    fn release_all_held_keys(&self) -> Result<(), DriverError> {
        self.held_keys.lock().unwrap().clear();
        Ok(())
    }

    fn is_elevated_admin_foreground(&self) -> Result<bool, DriverError> {
        Ok(self.elevated_admin.load(Ordering::SeqCst))
    }

    fn active_app_identity(&self) -> Result<Option<PrivateTarget>, DriverError> {
        Ok(self.active_target.lock().unwrap().clone())
    }

    fn list_running_apps(&self) -> Result<Vec<PrivateTarget>, DriverError> {
        Ok(self
            .active_target
            .lock()
            .unwrap()
            .iter()
            .cloned()
            .collect())
    }
}
