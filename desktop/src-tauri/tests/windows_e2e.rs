#[cfg(target_os = "windows")]
mod win_real_tests {
    use openfall_desktop_lib::driver::windows::WindowsDriver;
    use openfall_desktop_lib::driver::{DriverError, OsDriver, PrivateTarget};
    use openfall_desktop_lib::protocol::{
        ActionCommandPayload, CommandAction, CommandKind, ExecutionMode, PerceptionScope,
    };
    use openfall_desktop_lib::safety_client::{SafetyClient, SafetyDecision, SafetyError};

    fn e2e_enabled() -> bool {
        std::env::var("OPENFALL_WINDOWS_E2E").as_deref() == Ok("1")
    }

    #[test]
    fn windows_e2e_real_capture_uia_target_and_safety() {
        if !e2e_enabled() {
            eprintln!("Skipping windows_e2e (set OPENFALL_WINDOWS_E2E=1 to run)");
            return;
        }

        let driver = WindowsDriver::new();

        // 1. Real Win32 foreground window identity & elevation check
        let _elevated = driver
            .is_elevated_admin_foreground()
            .expect("elevation check should succeed");
        let active = driver
            .active_app_identity()
            .expect("active_app_identity should succeed");

        // 2. Real FullscreenPixels capture (DXGI or GDI BitBlt fallback)
        let full = driver
            .capture_perception(PerceptionScope::FullscreenPixels, None)
            .expect("real Windows screen capture should succeed");
        assert!(full.frame_meta.width > 0 && full.frame_meta.width <= 1920);
        assert!(full.frame_meta.height > 0);
        if let Some(tree) = &full.a11y_tree {
            for el in &tree.elements {
                assert!(!el.is_password, "password elements must be excluded");
                assert!(el.tag.starts_with('#'));
            }
        }
        let jpeg = full.jpeg_bytes.expect("first frame must produce JPEG bytes");
        assert!(jpeg.len() > 2 && jpeg[0] == 0xFF && jpeg[1] == 0xD8, "valid JPEG SOI header");

        // 3. Real PrivateApp parallel capture & UIA password exclusion (when a foreground window exists)
        if let Some(target) = active {
            if let Ok(priv_snap) = driver.capture_perception(PerceptionScope::PrivateApp, Some(&target)) {
                let tree = priv_snap.a11y_tree.expect("PrivateApp must return a11y_tree");
                for el in &tree.elements {
                    assert!(!el.is_password, "password elements must be excluded");
                    assert!(el.tag.starts_with('#'));
                }
            }

            // Fail-closed target mismatch check
            let bogus = PrivateTarget {
                pid: target.pid.wrapping_add(999_999),
                start_time_ns: target.start_time_ns.wrapping_add(123),
                app_name: "BogusApp".into(),
            };
            assert!(matches!(
                driver.capture_perception(PerceptionScope::PrivateApp, Some(&bogus)),
                Err(DriverError::TargetMismatch { .. })
            ));
        }

        // 4. Mode safety & client-side guard checks
        let click_cmd = CommandAction {
            kind: CommandKind::Click,
            target_tag: Some("#1".into()),
            x: Some(10.0),
            y: Some(10.0),
            text: None,
            key: None,
            keys: None,
            delta_y: None,
            delta_x: None,
            app_name: None,
            command: None,
            ms: None,
        };
        let dry = driver
            .execute_action(ExecutionMode::DryRun, &click_cmd, None)
            .expect("DryRun should succeed as no-op");
        assert!(!dry.executed);
        assert!(matches!(
            driver.execute_action(ExecutionMode::Guide, &click_cmd, None),
            Err(DriverError::UnsupportedMode(_))
        ));

        let mut safety = SafetyClient::new(false);
        let drive_payload = ActionCommandPayload {
            action_id: "w-1".into(),
            task_id: "t-1".into(),
            command: click_cmd,
            mode: ExecutionMode::Drive,
            requires_confirm: false,
            confirm_id: None,
            target_tag: None,
            target_bounds: None,
            narration: None,
        };
        assert_eq!(
            safety.authorize_action(&drive_payload, ExecutionMode::Drive, None),
            Err(SafetyError::DriveNotOptedIn)
        );
        let dry_payload = ActionCommandPayload {
            mode: ExecutionMode::DryRun,
            ..drive_payload
        };
        assert_eq!(
            safety.authorize_action(&dry_payload, ExecutionMode::DryRun, None),
            Ok(SafetyDecision::DryRunNoOp)
        );

        // 5. release_all_held_keys should succeed cleanly
        driver
            .release_all_held_keys()
            .expect("release_all_held_keys should succeed");
    }
}

#[cfg(not(target_os = "windows"))]
#[test]
fn windows_e2e_skipped_non_windows() {
    // No-op on non-Windows hosts
}
