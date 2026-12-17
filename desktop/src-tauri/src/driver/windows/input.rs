use crate::driver::{ActionOutcome, DriverError, OPENFALL_INPUT_TAG};
use crate::protocol::{CommandAction, CommandKind};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowsHookEvent {
    EscPressed,
    DoubleEscEmergency,
    HumanTakeover,
    CtrlSpaceDown,
    CtrlSpaceUp,
}

#[cfg(target_os = "windows")]
mod imp {
    use super::*;
    use crate::safety_client::DoubleEscDetector;
    use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
    use std::sync::{mpsc, Mutex, OnceLock};
    use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM};
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        GetAsyncKeyState, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT,
        KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN,
        MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
        MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEINPUT, VIRTUAL_KEY, VK_BACK, VK_CONTROL,
        VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LCONTROL, VK_LEFT, VK_LWIN, VK_MENU,
        VK_NEXT, VK_PRIOR, VK_RCONTROL, VK_RETURN, VK_RIGHT, VK_RWIN, VK_SHIFT, VK_SPACE, VK_TAB,
        VK_UP,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, DispatchMessageW, GetMessageW, GetSystemMetrics, SetWindowsHookExW,
        TranslateMessage, UnhookWindowsHookEx, KBDLLHOOKSTRUCT, MSG, MSLLHOOKSTRUCT,
        SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
        WHEEL_DELTA, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN,
        WM_MOUSEMOVE, WM_RBUTTONDOWN, WM_SYSKEYDOWN, WM_SYSKEYUP,
    };

    static HELD_VKS: OnceLock<Mutex<Vec<u16>>> = OnceLock::new();
    static DRIVE_ACTIVE: AtomicBool = AtomicBool::new(false);
    static HUMAN_TAKEOVER: AtomicBool = AtomicBool::new(false);
    static LAST_SYNTH_X: AtomicI32 = AtomicI32::new(i32::MIN);
    static LAST_SYNTH_Y: AtomicI32 = AtomicI32::new(i32::MIN);

    static HOOK_SENDER: OnceLock<Mutex<Option<mpsc::Sender<WindowsHookEvent>>>> = OnceLock::new();
    static DOUBLE_ESC: OnceLock<Mutex<DoubleEscDetector>> = OnceLock::new();
    static CTRL_DOWN: AtomicBool = AtomicBool::new(false);
    static SPACE_PTT_ACTIVE: AtomicBool = AtomicBool::new(false);

    fn held_vks() -> &'static Mutex<Vec<u16>> {
        HELD_VKS.get_or_init(|| Mutex::new(Vec::new()))
    }

    fn hook_sender() -> &'static Mutex<Option<mpsc::Sender<WindowsHookEvent>>> {
        HOOK_SENDER.get_or_init(|| Mutex::new(None))
    }

    fn double_esc_detector() -> &'static Mutex<DoubleEscDetector> {
        DOUBLE_ESC.get_or_init(|| Mutex::new(DoubleEscDetector::new()))
    }

    fn emit_hook_event(ev: WindowsHookEvent) {
        if let Ok(guard) = hook_sender().lock() {
            if let Some(tx) = guard.as_ref() {
                let _ = tx.send(ev);
            }
        }
    }

    pub fn take_human_takeover_flag() -> bool {
        HUMAN_TAKEOVER.swap(false, Ordering::SeqCst)
    }

    pub fn clear_human_takeover_flag() {
        HUMAN_TAKEOVER.store(false, Ordering::SeqCst);
    }

    unsafe extern "system" fn kb_hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code >= 0 && lparam.0 != 0 {
            let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
            if kb.dwExtraInfo != OPENFALL_INPUT_TAG as usize {
                let msg = wparam.0 as u32;
                let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
                let is_up = msg == WM_KEYUP || msg == WM_SYSKEYUP;
                let vk = kb.vkCode as u16;

                if vk == VK_CONTROL.0 || vk == VK_LCONTROL.0 || vk == VK_RCONTROL.0 {
                    CTRL_DOWN.store(is_down, Ordering::SeqCst);
                    if is_up && SPACE_PTT_ACTIVE.swap(false, Ordering::SeqCst) {
                        emit_hook_event(WindowsHookEvent::CtrlSpaceUp);
                    }
                } else if vk == VK_SPACE.0 {
                    let ctrl_held = CTRL_DOWN.load(Ordering::SeqCst)
                        || ((GetAsyncKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0);
                    if is_down && ctrl_held {
                        if !SPACE_PTT_ACTIVE.swap(true, Ordering::SeqCst) {
                            emit_hook_event(WindowsHookEvent::CtrlSpaceDown);
                        }
                    } else if is_up && SPACE_PTT_ACTIVE.swap(false, Ordering::SeqCst) {
                        emit_hook_event(WindowsHookEvent::CtrlSpaceUp);
                    }
                } else if vk == VK_ESCAPE.0 && is_down {
                    emit_hook_event(WindowsHookEvent::EscPressed);
                    if let Ok(mut det) = double_esc_detector().lock() {
                        if det.record_esc() {
                            emit_hook_event(WindowsHookEvent::DoubleEscEmergency);
                        }
                    }
                }
            }
        }
        // Passive hook: never swallow single Esc or other keys.
        CallNextHookEx(None, code, wparam, lparam)
    }

    unsafe extern "system" fn mouse_hook_proc(
        code: i32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if code >= 0 && lparam.0 != 0 && DRIVE_ACTIVE.load(Ordering::SeqCst) {
            let ms = &*(lparam.0 as *const MSLLHOOKSTRUCT);
            if ms.dwExtraInfo != OPENFALL_INPUT_TAG as usize {
                let msg = wparam.0 as u32;
                let moved_far = if msg == WM_MOUSEMOVE {
                    let sx = LAST_SYNTH_X.load(Ordering::SeqCst);
                    let sy = LAST_SYNTH_Y.load(Ordering::SeqCst);
                    if sx == i32::MIN {
                        true
                    } else {
                        (ms.pt.x - sx).abs() > 12 || (ms.pt.y - sy).abs() > 12
                    }
                } else {
                    msg == WM_LBUTTONDOWN || msg == WM_RBUTTONDOWN
                };

                if moved_far && !HUMAN_TAKEOVER.swap(true, Ordering::SeqCst) {
                    emit_hook_event(WindowsHookEvent::HumanTakeover);
                }
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }

    /// Spawns a background Win32 message-pump thread hosting passive `WH_KEYBOARD_LL` and `WH_MOUSE_LL` hooks.
    pub fn start_passive_hooks(tx: mpsc::Sender<WindowsHookEvent>) {
        *hook_sender().lock().unwrap() = Some(tx);
        std::thread::Builder::new()
            .name("openfall-win-hooks".to_string())
            .spawn(|| unsafe {
                let kb = SetWindowsHookExW(WH_KEYBOARD_LL, Some(kb_hook_proc), HINSTANCE::default(), 0);
                let ms = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook_proc), HINSTANCE::default(), 0);

                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }

                if let Ok(h) = kb {
                    let _ = UnhookWindowsHookEx(h);
                }
                if let Ok(h) = ms {
                    let _ = UnhookWindowsHookEx(h);
                }
            })
            .ok();
    }

    fn send_inputs(inputs: &[INPUT]) -> Result<(), DriverError> {
        if inputs.is_empty() {
            return Ok(());
        }
        let sent = unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) };
        if sent as usize != inputs.len() {
            return Err(DriverError::ActionFailed(format!(
                "SendInput sent {sent} of {} events",
                inputs.len()
            )));
        }
        Ok(())
    }

    fn logical_to_abs_virtual(lx: f64, ly: f64, scale_factor: f64) -> (i32, i32, i32, i32) {
        let safe_scale = if scale_factor > 0.0 { scale_factor } else { 1.0 };
        let px = (lx * safe_scale).round() as i32;
        let py = (ly * safe_scale).round() as i32;
        unsafe {
            let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1);
            let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1);
            let nx = (((px - vx) as i64 * 65535) / (vw as i64)).clamp(0, 65535) as i32;
            let ny = (((py - vy) as i64 * 65535) / (vh as i64)).clamp(0, 65535) as i32;
            (nx, ny, px, py)
        }
    }

    fn mouse_input(dx: i32, dy: i32, mouse_data: u32, flags: windows::Win32::UI::Input::KeyboardAndMouse::MOUSE_EVENT_FLAGS) -> INPUT {
        INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx,
                    dy,
                    mouseData: mouse_data,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: OPENFALL_INPUT_TAG as usize,
                },
            },
        }
    }

    fn key_input(vk: VIRTUAL_KEY, flags: windows::Win32::UI::Input::KeyboardAndMouse::KEYBD_EVENT_FLAGS) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: OPENFALL_INPUT_TAG as usize,
                },
            },
        }
    }

    pub fn parse_virtual_key(name: &str) -> Result<VIRTUAL_KEY, DriverError> {
        let norm = name.trim().to_lowercase();
        match norm.as_str() {
            "enter" | "return" => Ok(VK_RETURN),
            "esc" | "escape" => Ok(VK_ESCAPE),
            "tab" => Ok(VK_TAB),
            "space" | " " => Ok(VK_SPACE),
            "backspace" => Ok(VK_BACK),
            "delete" | "del" => Ok(VK_DELETE),
            "up" => Ok(VK_UP),
            "down" => Ok(VK_DOWN),
            "left" => Ok(VK_LEFT),
            "right" => Ok(VK_RIGHT),
            "home" => Ok(VK_HOME),
            "end" => Ok(VK_END),
            "pageup" | "pgup" => Ok(VK_PRIOR),
            "pagedown" | "pgdn" => Ok(VK_NEXT),
            "ctrl" | "control" => Ok(VK_CONTROL),
            "shift" => Ok(VK_SHIFT),
            "alt" | "menu" => Ok(VK_MENU),
            "win" | "meta" | "cmd" | "super" => Ok(VK_LWIN),
            s if s.len() == 1 => {
                let ch = s.chars().next().unwrap().to_ascii_uppercase();
                if ch.is_ascii_alphanumeric() {
                    Ok(VIRTUAL_KEY(ch as u16))
                } else {
                    Err(DriverError::ActionFailed(format!("unsupported key: {name}")))
                }
            }
            s if s.starts_with('f') => {
                if let Ok(n) = s[1..].parse::<u16>() {
                    if (1..=12).contains(&n) {
                        return Ok(VIRTUAL_KEY(0x70 + (n - 1)));
                    }
                }
                Err(DriverError::ActionFailed(format!("unsupported key: {name}")))
            }
            _ => Err(DriverError::ActionFailed(format!("unsupported key: {name}"))),
        }
    }

    pub fn execute_drive_send_input(
        cmd: &CommandAction,
        resolved_xy: Option<(f64, f64)>,
        scale_factor: f64,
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

        match cmd.kind {
            CommandKind::Click | CommandKind::DoubleClick | CommandKind::RightClick => {
                let (lx, ly) = coords.ok_or_else(|| {
                    DriverError::ActionFailed("click requires target coordinates or resolved tag".into())
                })?;
                let (nx, ny, px, py) = logical_to_abs_virtual(lx, ly, scale_factor);
                LAST_SYNTH_X.store(px, Ordering::SeqCst);
                LAST_SYNTH_Y.store(py, Ordering::SeqCst);
                let move_ev = mouse_input(
                    nx,
                    ny,
                    0,
                    MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                );
                let inputs = match cmd.kind {
                    CommandKind::Click => vec![
                        move_ev,
                        mouse_input(nx, ny, 0, MOUSEEVENTF_LEFTDOWN | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK),
                        mouse_input(nx, ny, 0, MOUSEEVENTF_LEFTUP | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK),
                    ],
                    CommandKind::DoubleClick => vec![
                        move_ev,
                        mouse_input(nx, ny, 0, MOUSEEVENTF_LEFTDOWN | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK),
                        mouse_input(nx, ny, 0, MOUSEEVENTF_LEFTUP | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK),
                        mouse_input(nx, ny, 0, MOUSEEVENTF_LEFTDOWN | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK),
                        mouse_input(nx, ny, 0, MOUSEEVENTF_LEFTUP | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK),
                    ],
                    CommandKind::RightClick => vec![
                        move_ev,
                        mouse_input(nx, ny, 0, MOUSEEVENTF_RIGHTDOWN | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK),
                        mouse_input(nx, ny, 0, MOUSEEVENTF_RIGHTUP | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK),
                    ],
                    _ => unreachable!(),
                };
                send_inputs(&inputs)?;
            }
            CommandKind::Type | CommandKind::SetValue => {
                if let Some((lx, ly)) = coords {
                    let (nx, ny, px, py) = logical_to_abs_virtual(lx, ly, scale_factor);
                    LAST_SYNTH_X.store(px, Ordering::SeqCst);
                    LAST_SYNTH_Y.store(py, Ordering::SeqCst);
                    send_inputs(&[
                        mouse_input(nx, ny, 0, MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK),
                        mouse_input(nx, ny, 0, MOUSEEVENTF_LEFTDOWN | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK),
                        mouse_input(nx, ny, 0, MOUSEEVENTF_LEFTUP | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK),
                    ])?;
                }
                let text = cmd.text.as_deref().unwrap_or("");
                let mut inputs = Vec::with_capacity(text.len() * 2);
                for code_unit in text.encode_utf16() {
                    inputs.push(INPUT {
                        r#type: INPUT_KEYBOARD,
                        Anonymous: INPUT_0 {
                            ki: KEYBDINPUT {
                                wVk: VIRTUAL_KEY(0),
                                wScan: code_unit,
                                dwFlags: KEYEVENTF_UNICODE,
                                time: 0,
                                dwExtraInfo: OPENFALL_INPUT_TAG as usize,
                            },
                        },
                    });
                    inputs.push(INPUT {
                        r#type: INPUT_KEYBOARD,
                        Anonymous: INPUT_0 {
                            ki: KEYBDINPUT {
                                wVk: VIRTUAL_KEY(0),
                                wScan: code_unit,
                                dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                                time: 0,
                                dwExtraInfo: OPENFALL_INPUT_TAG as usize,
                            },
                        },
                    });
                }
                send_inputs(&inputs)?;
            }
            CommandKind::Key => {
                let key_name = cmd
                    .key
                    .as_deref()
                    .ok_or_else(|| DriverError::ActionFailed("key action missing key".into()))?;
                let vk = parse_virtual_key(key_name)?;
                {
                    held_vks().lock().unwrap().push(vk.0);
                }
                let res = send_inputs(&[
                    key_input(vk, Default::default()),
                    key_input(vk, KEYEVENTF_KEYUP),
                ]);
                held_vks().lock().unwrap().retain(|&k| k != vk.0);
                res?;
            }
            CommandKind::Hotkey => {
                let keys = cmd
                    .keys
                    .as_ref()
                    .ok_or_else(|| DriverError::ActionFailed("hotkey action missing keys".into()))?;
                let mut vks = Vec::with_capacity(keys.len());
                for k in keys {
                    vks.push(parse_virtual_key(k)?);
                }
                {
                    let mut held = held_vks().lock().unwrap();
                    for &vk in &vks {
                        held.push(vk.0);
                    }
                }
                let mut inputs = Vec::with_capacity(vks.len() * 2);
                for &vk in &vks {
                    inputs.push(key_input(vk, Default::default()));
                }
                for &vk in vks.iter().rev() {
                    inputs.push(key_input(vk, KEYEVENTF_KEYUP));
                }
                let res = send_inputs(&inputs);
                {
                    let mut held = held_vks().lock().unwrap();
                    for vk in vks {
                        held.retain(|&k| k != vk.0);
                    }
                }
                res?;
            }
            CommandKind::Scroll => {
                let dy = cmd.delta_y.unwrap_or(1);
                let wheel = (-dy * i64::from(WHEEL_DELTA)) as i32 as u32;
                send_inputs(&[mouse_input(0, 0, wheel, MOUSEEVENTF_WHEEL)])?;
            }
            CommandKind::Wait => {
                std::thread::sleep(std::time::Duration::from_millis(cmd.ms.unwrap_or(100)));
            }
            CommandKind::Say | CommandKind::Done | CommandKind::Abort => {}
            CommandKind::OpenApp => {
                if let Some(app) = &cmd.app_name {
                    std::process::Command::new("cmd")
                        .args(["/C", "start", "", app])
                        .spawn()
                        .map_err(|e| DriverError::ActionFailed(format!("open_app failed: {e}")))?;
                }
            }
            CommandKind::Shell => {
                if let Some(shell_cmd) = &cmd.command {
                    let out = std::process::Command::new("cmd")
                        .args(["/C", shell_cmd])
                        .output()
                        .map_err(|e| DriverError::ActionFailed(format!("shell failed: {e}")))?;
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
                    "unsupported Drive command {other:?}"
                )));
            }
        }

        let takeover = take_human_takeover_flag();
        Ok(ActionOutcome {
            executed: !takeover,
            message: if takeover {
                "human mouse takeover detected".to_string()
            } else {
                format!("drive executed {:?}", cmd.kind)
            },
            human_takeover: takeover,
        })
    }

    pub fn release_all_held_keys() -> Result<(), DriverError> {
        let mut to_release: Vec<u16> = vec![
            VK_SHIFT.0,
            VK_CONTROL.0,
            VK_LCONTROL.0,
            VK_RCONTROL.0,
            VK_MENU.0,
            VK_LWIN.0,
            VK_RWIN.0,
        ];
        {
            let mut held = held_vks().lock().unwrap();
            to_release.extend(held.drain(..));
        }
        to_release.sort_unstable();
        to_release.dedup();
        let inputs: Vec<INPUT> = to_release
            .into_iter()
            .map(|vk| key_input(VIRTUAL_KEY(vk), KEYEVENTF_KEYUP))
            .collect();
        let _ = send_inputs(&inputs);
        Ok(())
    }
}

#[cfg(target_os = "windows")]
pub use imp::*;

#[cfg(not(target_os = "windows"))]
pub fn release_all_held_keys() -> Result<(), DriverError> {
    Err(DriverError::PlatformUnavailable(
        "Windows input unavailable on this OS".to_string(),
    ))
}
