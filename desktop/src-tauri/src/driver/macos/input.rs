use crate::driver::DriverError;
#[cfg(target_os = "macos")]
use crate::driver::{ActionOutcome, OPENFALL_INPUT_TAG};
#[cfg(target_os = "macos")]
use crate::protocol::{CommandAction, CommandKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MacosHookEvent {
    EscPressed,
    DoubleEscEmergency,
    HumanTakeover,
    CtrlSpaceDown,
    CtrlSpaceUp,
}

#[cfg(target_os = "macos")]
mod imp {
    use super::*;
    use crate::safety_client::DoubleEscDetector;
    use core_foundation::base::{CFRelease, CFTypeRef};
    use core_foundation::runloop::{kCFRunLoopCommonModes, CFRunLoopAddSource, CFRunLoopGetCurrent, CFRunLoopRun};
    use core_graphics::geometry::CGPoint;
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{mpsc, Mutex, OnceLock};

    type CGEventRef = *mut c_void;
    type CGEventSourceRef = *const c_void;
    type CFMachPortRef = *mut c_void;
    type CFRunLoopSourceRef = *mut c_void;

    const K_CG_HID_EVENT_TAP: u32 = 0;
    const K_CG_SESSION_EVENT_TAP: u32 = 1;
    const K_CG_HEAD_INSERT_EVENT_TAP: u32 = 0;
    const K_CG_EVENT_TAP_OPTION_LISTEN_ONLY: u32 = 1;

    const K_CG_EVENT_LEFT_MOUSE_DOWN: u32 = 1;
    const K_CG_EVENT_LEFT_MOUSE_UP: u32 = 2;
    const K_CG_EVENT_RIGHT_MOUSE_DOWN: u32 = 3;
    const K_CG_EVENT_RIGHT_MOUSE_UP: u32 = 4;
    const K_CG_EVENT_MOUSE_MOVED: u32 = 5;
    const K_CG_EVENT_KEY_DOWN: u32 = 10;
    const K_CG_EVENT_KEY_UP: u32 = 11;
    const K_CG_EVENT_FLAGS_CHANGED: u32 = 12;
    const K_CG_EVENT_SCROLL_WHEEL: u32 = 22;

    const K_CG_MOUSE_BUTTON_LEFT: u32 = 0;
    const K_CG_MOUSE_BUTTON_RIGHT: u32 = 1;
    const K_CG_SCROLL_EVENT_UNIT_LINE: u32 = 1;
    const K_CG_EVENT_SOURCE_USER_DATA: u32 = 42;
    const K_CG_KEYBOARD_EVENT_KEYCODE: u32 = 9;
    const K_CG_EVENT_FLAG_MASK_CONTROL: u64 = 0x0004_0000;
    const K_CG_EVENT_FLAG_MASK_SHIFT: u64 = 0x0002_0000;
    const K_CG_EVENT_FLAG_MASK_ALTERNATE: u64 = 0x0008_0000;
    const K_CG_EVENT_FLAG_MASK_COMMAND: u64 = 0x0010_0000;

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGEventCreateMouseEvent(
            source: CGEventSourceRef,
            mouse_type: u32,
            mouse_cursor_position: CGPoint,
            mouse_button: u32,
        ) -> CGEventRef;
        fn CGEventCreateKeyboardEvent(
            source: CGEventSourceRef,
            virtual_key: u16,
            key_down: bool,
        ) -> CGEventRef;
        fn CGEventCreateScrollWheelEvent(
            source: CGEventSourceRef,
            units: u32,
            wheel_count: u32,
            wheel1: i32,
        ) -> CGEventRef;
        fn CGEventKeyboardSetUnicodeString(
            event: CGEventRef,
            string_length: usize,
            unicode_string: *const u16,
        );
        fn CGEventSetFlags(event: CGEventRef, flags: u64);
        fn CGEventGetFlags(event: CGEventRef) -> u64;
        fn CGEventSetIntegerValueField(event: CGEventRef, field: u32, value: i64);
        fn CGEventGetIntegerValueField(event: CGEventRef, field: u32) -> i64;
        fn CGEventPost(tap: u32, event: CGEventRef);
        fn CGEventPostToPid(pid: i32, event: CGEventRef);
        fn CGEventTapCreate(
            tap: u32,
            place: u32,
            options: u32,
            events_of_interest: u64,
            callback: extern "C" fn(*mut c_void, u32, CGEventRef, *mut c_void) -> CGEventRef,
            user_info: *mut c_void,
        ) -> CFMachPortRef;
        fn CGEventTapEnable(tap: CFMachPortRef, enable: bool);
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFMachPortCreateRunLoopSource(
            allocator: *const c_void,
            port: CFMachPortRef,
            order: isize,
        ) -> CFRunLoopSourceRef;
    }

    static HELD_KEYCODES: OnceLock<Mutex<Vec<u16>>> = OnceLock::new();
    static DRIVE_ACTIVE: AtomicBool = AtomicBool::new(false);
    static HUMAN_TAKEOVER: AtomicBool = AtomicBool::new(false);
    static HOOK_SENDER: OnceLock<Mutex<Option<mpsc::Sender<MacosHookEvent>>>> = OnceLock::new();
    static DOUBLE_ESC: OnceLock<Mutex<DoubleEscDetector>> = OnceLock::new();
    static SPACE_PTT_ACTIVE: AtomicBool = AtomicBool::new(false);

    fn held_keycodes() -> &'static Mutex<Vec<u16>> {
        HELD_KEYCODES.get_or_init(|| Mutex::new(Vec::new()))
    }

    fn hook_sender() -> &'static Mutex<Option<mpsc::Sender<MacosHookEvent>>> {
        HOOK_SENDER.get_or_init(|| Mutex::new(None))
    }

    fn double_esc_detector() -> &'static Mutex<DoubleEscDetector> {
        DOUBLE_ESC.get_or_init(|| Mutex::new(DoubleEscDetector::new()))
    }

    fn emit_hook_event(ev: MacosHookEvent) {
        if let Ok(guard) = hook_sender().lock() {
            if let Some(tx) = guard.as_ref() {
                let _ = tx.send(ev);
            }
        }
    }

    extern "C" fn event_tap_callback(
        _proxy: *mut c_void,
        event_type: u32,
        event: CGEventRef,
        _user_info: *mut c_void,
    ) -> CGEventRef {
        if event.is_null() {
            return event;
        }
        unsafe {
            let user_data = CGEventGetIntegerValueField(event, K_CG_EVENT_SOURCE_USER_DATA);
            if user_data != OPENFALL_INPUT_TAG as i64 {
                if event_type == K_CG_EVENT_KEY_DOWN {
                    let keycode =
                        CGEventGetIntegerValueField(event, K_CG_KEYBOARD_EVENT_KEYCODE) as u16;
                    let flags = CGEventGetFlags(event);
                    if keycode == 53 {
                        emit_hook_event(MacosHookEvent::EscPressed);
                        if let Ok(mut det) = double_esc_detector().lock() {
                            if det.record_esc() {
                                emit_hook_event(MacosHookEvent::DoubleEscEmergency);
                            }
                        }
                    } else if keycode == 49 && (flags & K_CG_EVENT_FLAG_MASK_CONTROL) != 0 {
                        if !SPACE_PTT_ACTIVE.swap(true, Ordering::SeqCst) {
                            emit_hook_event(MacosHookEvent::CtrlSpaceDown);
                        }
                    }
                } else if event_type == K_CG_EVENT_KEY_UP {
                    let keycode =
                        CGEventGetIntegerValueField(event, K_CG_KEYBOARD_EVENT_KEYCODE) as u16;
                    if keycode == 49 && SPACE_PTT_ACTIVE.swap(false, Ordering::SeqCst) {
                        emit_hook_event(MacosHookEvent::CtrlSpaceUp);
                    }
                } else if event_type == K_CG_EVENT_FLAGS_CHANGED {
                    let flags = CGEventGetFlags(event);
                    if (flags & K_CG_EVENT_FLAG_MASK_CONTROL) == 0
                        && SPACE_PTT_ACTIVE.swap(false, Ordering::SeqCst)
                    {
                        emit_hook_event(MacosHookEvent::CtrlSpaceUp);
                    }
                } else if DRIVE_ACTIVE.load(Ordering::SeqCst)
                    && matches!(
                        event_type,
                        K_CG_EVENT_MOUSE_MOVED
                            | K_CG_EVENT_LEFT_MOUSE_DOWN
                            | K_CG_EVENT_RIGHT_MOUSE_DOWN
                    )
                {
                    if !HUMAN_TAKEOVER.swap(true, Ordering::SeqCst) {
                        emit_hook_event(MacosHookEvent::HumanTakeover);
                    }
                }
            }
        }
        // Listen-only tap: never swallows single Esc or other user events.
        event
    }

    pub fn start_passive_event_tap(tx: mpsc::Sender<MacosHookEvent>) {
        *hook_sender().lock().unwrap() = Some(tx);
        std::thread::Builder::new()
            .name("openfall-macos-tap".to_string())
            .spawn(|| unsafe {
                let mask = (1u64 << K_CG_EVENT_KEY_DOWN)
                    | (1u64 << K_CG_EVENT_KEY_UP)
                    | (1u64 << K_CG_EVENT_FLAGS_CHANGED)
                    | (1u64 << K_CG_EVENT_MOUSE_MOVED)
                    | (1u64 << K_CG_EVENT_LEFT_MOUSE_DOWN)
                    | (1u64 << K_CG_EVENT_RIGHT_MOUSE_DOWN);
                let tap = CGEventTapCreate(
                    K_CG_SESSION_EVENT_TAP,
                    K_CG_HEAD_INSERT_EVENT_TAP,
                    K_CG_EVENT_TAP_OPTION_LISTEN_ONLY,
                    mask,
                    event_tap_callback,
                    std::ptr::null_mut(),
                );
                if tap.is_null() {
                    return;
                }
                let src = CFMachPortCreateRunLoopSource(std::ptr::null(), tap, 0);
                if !src.is_null() {
                    let rl = CFRunLoopGetCurrent();
                    CFRunLoopAddSource(rl, src as _, kCFRunLoopCommonModes);
                    CGEventTapEnable(tap, true);
                    CFRunLoopRun();
                    CFRelease(src as CFTypeRef);
                }
                CFRelease(tap as CFTypeRef);
            })
            .ok();
    }

    fn post_tagged(ev: CGEventRef) {
        if !ev.is_null() {
            unsafe {
                CGEventSetIntegerValueField(
                    ev,
                    K_CG_EVENT_SOURCE_USER_DATA,
                    OPENFALL_INPUT_TAG as i64,
                );
                CGEventPost(K_CG_HID_EVENT_TAP, ev);
                CFRelease(ev as CFTypeRef);
            }
        }
    }

    fn macos_keycode(name: &str) -> Result<u16, DriverError> {
        match name.trim().to_lowercase().as_str() {
            "enter" | "return" => Ok(36),
            "tab" => Ok(48),
            "space" | " " => Ok(49),
            "backspace" | "delete" => Ok(51),
            "esc" | "escape" => Ok(53),
            "left" => Ok(123),
            "right" => Ok(124),
            "down" => Ok(125),
            "up" => Ok(126),
            "a" => Ok(0),
            "s" => Ok(1),
            "d" => Ok(2),
            "f" => Ok(3),
            "h" => Ok(4),
            "g" => Ok(5),
            "z" => Ok(6),
            "x" => Ok(7),
            "c" => Ok(8),
            "v" => Ok(9),
            "b" => Ok(11),
            "q" => Ok(12),
            "w" => Ok(13),
            "e" => Ok(14),
            "r" => Ok(15),
            "y" => Ok(16),
            "t" => Ok(17),
            "1" => Ok(18),
            "2" => Ok(19),
            "3" => Ok(20),
            "4" => Ok(21),
            "6" => Ok(22),
            "5" => Ok(23),
            "9" => Ok(25),
            "7" => Ok(26),
            "8" => Ok(28),
            "0" => Ok(29),
            "=" => Ok(24),
            "-" => Ok(27),
            "o" => Ok(31),
            "u" => Ok(32),
            "i" => Ok(34),
            "p" => Ok(35),
            "l" => Ok(37),
            "j" => Ok(38),
            "k" => Ok(40),
            "n" => Ok(45),
            "m" => Ok(46),
            "cmd" | "command" | "meta" | "super" => Ok(55),
            "shift" => Ok(56),
            "alt" | "option" => Ok(58),
            "ctrl" | "control" => Ok(59),
            other => Err(DriverError::ActionFailed(format!(
                "unsupported macOS key: {other}"
            ))),
        }
    }

    pub fn execute_background_cgevent(pid: u32, cmd: &CommandAction) -> Result<ActionOutcome, DriverError> {
        let post = |event: CGEventRef| -> Result<(), DriverError> {
            if event.is_null() { return Err(DriverError::ActionFailed("Could not create targeted input event".into())); }
            unsafe {
                CGEventSetIntegerValueField(event, K_CG_EVENT_SOURCE_USER_DATA, OPENFALL_INPUT_TAG as i64);
                CGEventPostToPid(pid as i32, event);
                CFRelease(event as CFTypeRef);
            }
            Ok(())
        };
        unsafe {
            if cmd.kind == CommandKind::Scroll {
                let delta = -cmd.delta_y.unwrap_or(3).clamp(-100, 100) as i32;
                post(CGEventCreateScrollWheelEvent(std::ptr::null(), K_CG_SCROLL_EVENT_UNIT_LINE, 1, delta))?;
            } else {
                let keys = if cmd.kind == CommandKind::Hotkey { cmd.keys.clone().unwrap_or_default() } else { vec![cmd.key.clone().unwrap_or_default()] };
                let (key, modifiers) = keys.split_last().ok_or_else(|| DriverError::ActionFailed("Missing keyboard shortcut".into()))?;
                let mut flags = 0;
                for modifier in modifiers {
                    flags |= match modifier.to_ascii_lowercase().as_str() {
                        "ctrl" | "control" => K_CG_EVENT_FLAG_MASK_CONTROL,
                        "shift" => K_CG_EVENT_FLAG_MASK_SHIFT,
                        "alt" | "option" => K_CG_EVENT_FLAG_MASK_ALTERNATE,
                        "cmd" | "command" | "meta" => K_CG_EVENT_FLAG_MASK_COMMAND,
                        _ => return Err(DriverError::ActionFailed("Unsupported shortcut modifier".into())),
                    };
                }
                let code = macos_keycode(key)?;
                for down in [true, false] {
                    let event = CGEventCreateKeyboardEvent(std::ptr::null(), code, down);
                    if !event.is_null() { CGEventSetFlags(event, flags); }
                    post(event)?;
                }
            }
        }
        Ok(ActionOutcome { executed: true, message: "Sent input to the target application".into(), human_takeover: false })
    }

    pub fn execute_drive_cgevent(
        cmd: &CommandAction,
        resolved_xy: Option<(f64, f64)>,
    ) -> Result<ActionOutcome, DriverError> {
        struct DriveScope;
        impl Drop for DriveScope {
            fn drop(&mut self) {
                DRIVE_ACTIVE.store(false, Ordering::SeqCst);
            }
        }
        HUMAN_TAKEOVER.store(false, Ordering::SeqCst);
        DRIVE_ACTIVE.store(true, Ordering::SeqCst);
        let _guard = DriveScope;

        let coords = resolved_xy.or_else(|| match (cmd.x, cmd.y) {
            (Some(x), Some(y)) => Some((x, y)),
            _ => None,
        });

        unsafe {
            match cmd.kind {
                CommandKind::Click | CommandKind::DoubleClick | CommandKind::RightClick => {
                    let (x, y) = coords.ok_or_else(|| {
                        DriverError::ActionFailed("click requires coordinates or tag".into())
                    })?;
                    let pt = CGPoint::new(x, y);
                    post_tagged(CGEventCreateMouseEvent(
                        std::ptr::null(),
                        K_CG_EVENT_MOUSE_MOVED,
                        pt,
                        K_CG_MOUSE_BUTTON_LEFT,
                    ));
                    match cmd.kind {
                        CommandKind::Click => {
                            post_tagged(CGEventCreateMouseEvent(
                                std::ptr::null(),
                                K_CG_EVENT_LEFT_MOUSE_DOWN,
                                pt,
                                K_CG_MOUSE_BUTTON_LEFT,
                            ));
                            post_tagged(CGEventCreateMouseEvent(
                                std::ptr::null(),
                                K_CG_EVENT_LEFT_MOUSE_UP,
                                pt,
                                K_CG_MOUSE_BUTTON_LEFT,
                            ));
                        }
                        CommandKind::DoubleClick => {
                            for _ in 0..2 {
                                post_tagged(CGEventCreateMouseEvent(
                                    std::ptr::null(),
                                    K_CG_EVENT_LEFT_MOUSE_DOWN,
                                    pt,
                                    K_CG_MOUSE_BUTTON_LEFT,
                                ));
                                post_tagged(CGEventCreateMouseEvent(
                                    std::ptr::null(),
                                    K_CG_EVENT_LEFT_MOUSE_UP,
                                    pt,
                                    K_CG_MOUSE_BUTTON_LEFT,
                                ));
                            }
                        }
                        CommandKind::RightClick => {
                            post_tagged(CGEventCreateMouseEvent(
                                std::ptr::null(),
                                K_CG_EVENT_RIGHT_MOUSE_DOWN,
                                pt,
                                K_CG_MOUSE_BUTTON_RIGHT,
                            ));
                            post_tagged(CGEventCreateMouseEvent(
                                std::ptr::null(),
                                K_CG_EVENT_RIGHT_MOUSE_UP,
                                pt,
                                K_CG_MOUSE_BUTTON_RIGHT,
                            ));
                        }
                        _ => unreachable!(),
                    }
                }
                CommandKind::Type | CommandKind::SetValue => {
                    if let Some((x, y)) = coords {
                        let pt = CGPoint::new(x, y);
                        post_tagged(CGEventCreateMouseEvent(
                            std::ptr::null(),
                            K_CG_EVENT_LEFT_MOUSE_DOWN,
                            pt,
                            K_CG_MOUSE_BUTTON_LEFT,
                        ));
                        post_tagged(CGEventCreateMouseEvent(
                            std::ptr::null(),
                            K_CG_EVENT_LEFT_MOUSE_UP,
                            pt,
                            K_CG_MOUSE_BUTTON_LEFT,
                        ));
                    }
                    let text = cmd.text.as_deref().unwrap_or("");
                    let utf16: Vec<u16> = text.encode_utf16().collect();
                    for chunk in utf16.chunks(20) {
                        let down = CGEventCreateKeyboardEvent(std::ptr::null(), 0, true);
                        if !down.is_null() {
                            CGEventKeyboardSetUnicodeString(down, chunk.len(), chunk.as_ptr());
                            post_tagged(down);
                        }
                        let up = CGEventCreateKeyboardEvent(std::ptr::null(), 0, false);
                        if !up.is_null() {
                            CGEventKeyboardSetUnicodeString(up, chunk.len(), chunk.as_ptr());
                            post_tagged(up);
                        }
                    }
                }
                CommandKind::Key => {
                    let kc = macos_keycode(cmd.key.as_deref().unwrap_or(""))?;
                    held_keycodes().lock().unwrap().push(kc);
                    post_tagged(CGEventCreateKeyboardEvent(std::ptr::null(), kc, true));
                    post_tagged(CGEventCreateKeyboardEvent(std::ptr::null(), kc, false));
                    held_keycodes().lock().unwrap().retain(|&k| k != kc);
                }
                CommandKind::Hotkey => {
                    let keys = cmd.keys.as_ref().ok_or_else(|| {
                        DriverError::ActionFailed("hotkey requires keys".into())
                    })?;
                    let mut flags = 0u64;
                    let mut primary = None;
                    for k in keys {
                        match k.trim().to_lowercase().as_str() {
                            "cmd" | "command" | "meta" | "super" => {
                                flags |= K_CG_EVENT_FLAG_MASK_COMMAND;
                            }
                            "ctrl" | "control" => {
                                flags |= K_CG_EVENT_FLAG_MASK_CONTROL;
                            }
                            "shift" => {
                                flags |= K_CG_EVENT_FLAG_MASK_SHIFT;
                            }
                            "alt" | "option" => {
                                flags |= K_CG_EVENT_FLAG_MASK_ALTERNATE;
                            }
                            other => {
                                primary = Some(macos_keycode(other)?);
                            }
                        }
                    }
                    if let Some(kc) = primary {
                        held_keycodes().lock().unwrap().push(kc);
                        let down = CGEventCreateKeyboardEvent(std::ptr::null(), kc, true);
                        if !down.is_null() {
                            CGEventSetFlags(down, flags);
                            post_tagged(down);
                        }
                        let up = CGEventCreateKeyboardEvent(std::ptr::null(), kc, false);
                        if !up.is_null() {
                            CGEventSetFlags(up, flags);
                            post_tagged(up);
                        }
                        held_keycodes().lock().unwrap().retain(|&k| k != kc);
                    }
                }
                CommandKind::Scroll => {
                    // SPEC §2.3: delta_y > 0 scrolls down => macOS CGEventCreateScrollWheelEvent uses -delta_y
                    let dy = cmd.delta_y.unwrap_or(1);
                    post_tagged(CGEventCreateScrollWheelEvent(
                        std::ptr::null(),
                        K_CG_SCROLL_EVENT_UNIT_LINE,
                        1,
                        (-dy) as i32,
                    ));
                }
                CommandKind::Wait => {
                    std::thread::sleep(std::time::Duration::from_millis(cmd.ms.unwrap_or(100)));
                }
                CommandKind::Say | CommandKind::Done | CommandKind::Abort => {}
                CommandKind::OpenApp => {
                    if let Some(app) = &cmd.app_name {
                        std::process::Command::new("open")
                            .args(["-a", app])
                            .spawn()
                            .map_err(|e| DriverError::ActionFailed(format!("open -a failed: {e}")))?;
                    }
                }
                CommandKind::Shell => {
                    if let Some(shell_cmd) = &cmd.command {
                        let out = std::process::Command::new("sh")
                            .args(["-c", shell_cmd])
                            .output()
                            .map_err(|e| DriverError::ActionFailed(format!("sh -c failed: {e}")))?;
                        if !out.status.success() {
                            return Err(DriverError::ActionFailed(format!(
                                "shell exited with {:?}",
                                out.status.code()
                            )));
                        }
                    }
                }
                other => {
                    return Err(DriverError::ActionFailed(format!(
                        "unsupported macOS Drive command {other:?}"
                    )));
                }
            }
        }

        let takeover = HUMAN_TAKEOVER.swap(false, Ordering::SeqCst);
        Ok(ActionOutcome {
            executed: !takeover,
            message: if takeover {
                "human mouse takeover detected".to_string()
            } else {
                format!("macos drive executed {:?}", cmd.kind)
            },
            human_takeover: takeover,
        })
    }

    pub fn release_all_held_keys() -> Result<(), DriverError> {
        let mut codes: Vec<u16> = vec![55, 56, 58, 59];
        {
            let mut held = held_keycodes().lock().unwrap();
            codes.extend(held.drain(..));
        }
        codes.sort_unstable();
        codes.dedup();
        unsafe {
            for kc in codes {
                post_tagged(CGEventCreateKeyboardEvent(std::ptr::null(), kc, false));
            }
        }
        Ok(())
    }
}

#[cfg(target_os = "macos")]
pub use imp::*;

#[cfg(not(target_os = "macos"))]
pub fn release_all_held_keys() -> Result<(), DriverError> {
    Err(DriverError::PlatformUnavailable(
        "macOS input unavailable on this OS".to_string(),
    ))
}
