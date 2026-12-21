use crate::driver::{ActionOutcome, DriverError};
use crate::protocol::{A11yElement, Bounds, CommandAction, CommandKind};

/// Packs signed 16-bit client coordinates `(x, y)` into a Win32 `LPARAM` (`(y << 16) | (x & 0xffff)`).
pub fn pack_client_lparam(x: i32, y: i32) -> isize {
    let lo = (x as i16 as u16) as isize;
    let hi = ((y as i16 as u16) as isize) << 16;
    hi | lo
}

/// Maps a logical key name from Openfall's DSL (`enter`, `tab`, `esc`, etc.) into a Win32 VK code.
pub fn map_named_key_to_vk(key: &str) -> Option<u16> {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return None;
    }
    match trimmed.to_ascii_lowercase().as_str() {
        "enter" | "return" => Some(0x0D),
        "esc" | "escape" => Some(0x1B),
        "tab" => Some(0x09),
        "backspace" | "back" => Some(0x08),
        "space" | "spacebar" => Some(0x20),
        "left" => Some(0x25),
        "up" => Some(0x26),
        "right" => Some(0x27),
        "down" => Some(0x28),
        "delete" | "del" => Some(0x2E),
        "home" => Some(0x24),
        "end" => Some(0x23),
        "pageup" | "pgup" => Some(0x21),
        "pagedown" | "pgdn" => Some(0x22),
        other if other.len() == 1 => {
            let b = other.as_bytes()[0];
            if b.is_ascii_alphanumeric() {
                Some(b.to_ascii_uppercase() as u16)
            } else {
                None
            }
        }
        _ => None,
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use super::*;
    use std::collections::VecDeque;
    use windows::core::{Interface, BSTR};
    use windows::Win32::Foundation::{
        HWND, LPARAM, POINT, RECT, RPC_E_CHANGED_MODE, S_FALSE, S_OK, WPARAM,
    };
    use windows::Win32::Graphics::Gdi::ScreenToClient;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
    };
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationInvokePattern,
        IUIAutomationScrollPattern, IUIAutomationSelectionItemPattern, IUIAutomationTogglePattern,
        IUIAutomationValuePattern, ScrollAmount_NoAmount, ScrollAmount_SmallDecrement,
        ScrollAmount_SmallIncrement, UIA_ButtonControlTypeId, UIA_CheckBoxControlTypeId,
        UIA_ComboBoxControlTypeId, UIA_CONTROLTYPE_ID, UIA_DocumentControlTypeId,
        UIA_EditControlTypeId, UIA_HyperlinkControlTypeId, UIA_InvokePatternId,
        UIA_ListItemControlTypeId, UIA_MenuItemControlTypeId, UIA_RadioButtonControlTypeId,
        UIA_ScrollBarControlTypeId, UIA_ScrollPatternId, UIA_SelectionItemPatternId,
        UIA_SliderControlTypeId, UIA_TabItemControlTypeId, UIA_TextControlTypeId,
        UIA_TogglePatternId, UIA_TreeItemControlTypeId, UIA_ValuePatternId,
        UIA_WindowControlTypeId,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        ChildWindowFromPointEx, GetGUIThreadInfo, GetWindowThreadProcessId, GetWindowRect, GUITHREADINFO, PostMessageW, CWP_SKIPINVISIBLE, WM_CHAR,
        WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEWHEEL,
        WM_RBUTTONDOWN, WM_RBUTTONUP,
    };

    const MK_LBUTTON_FLAG: usize = 0x0001;
    const MK_RBUTTON_FLAG: usize = 0x0002;

    const MAX_ELEMENTS: usize = 120;
    const MAX_DEPTH: usize = 12;

    struct ComMtaGuard {
        should_uninit: bool,
    }

    impl ComMtaGuard {
        fn enter() -> Result<Self, DriverError> {
            unsafe {
                let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
                if hr == S_OK || hr == S_FALSE {
                    Ok(Self {
                        should_uninit: true,
                    })
                } else if hr == RPC_E_CHANGED_MODE {
                    Ok(Self {
                        should_uninit: false,
                    })
                } else {
                    Err(DriverError::CaptureFailed(format!(
                        "CoInitializeEx(COINIT_MULTITHREADED) failed: {hr:?}"
                    )))
                }
            }
        }
    }

    impl Drop for ComMtaGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                unsafe {
                    CoUninitialize();
                }
            }
        }
    }

    fn control_type_to_role(ct: UIA_CONTROLTYPE_ID) -> &'static str {
        if ct == UIA_ButtonControlTypeId {
            "button"
        } else if ct == UIA_EditControlTypeId || ct == UIA_DocumentControlTypeId {
            "textbox"
        } else if ct == UIA_CheckBoxControlTypeId {
            "checkbox"
        } else if ct == UIA_RadioButtonControlTypeId {
            "radio"
        } else if ct == UIA_ComboBoxControlTypeId {
            "combobox"
        } else if ct == UIA_MenuItemControlTypeId {
            "menuitem"
        } else if ct == UIA_TabItemControlTypeId {
            "tab"
        } else if ct == UIA_ListItemControlTypeId {
            "listitem"
        } else if ct == UIA_TreeItemControlTypeId {
            "treeitem"
        } else if ct == UIA_HyperlinkControlTypeId {
            "link"
        } else if ct == UIA_ScrollBarControlTypeId {
            "scrollbar"
        } else if ct == UIA_SliderControlTypeId {
            "slider"
        } else if ct == UIA_TextControlTypeId {
            "text"
        } else if ct == UIA_WindowControlTypeId {
            "window"
        } else {
            "element"
        }
    }

    fn create_uia() -> Result<IUIAutomation, DriverError> {
        unsafe {
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| DriverError::CaptureFailed(format!("CoCreateInstance(CUIAutomation): {e}")))
        }
    }

    fn collect_elements_with_uia(
        uia: &IUIAutomation,
        hwnd: HWND,
        scale_factor: f64,
    ) -> Result<Vec<(A11yElement, IUIAutomationElement)>, DriverError> {
        unsafe {
            let root = uia
                .ElementFromHandle(hwnd)
                .map_err(|e| DriverError::CaptureFailed(format!("ElementFromHandle: {e}")))?;
            let walker = uia
                .ControlViewWalker()
                .map_err(|e| DriverError::CaptureFailed(format!("ControlViewWalker: {e}")))?;

            let safe_scale = if scale_factor > 0.0 { scale_factor } else { 1.0 };
            let mut out = Vec::new();
            let mut queue: VecDeque<(IUIAutomationElement, usize)> = VecDeque::new();
            queue.push_back((root, 0));

            while let Some((elem, depth)) = queue.pop_front() {
                if out.len() >= MAX_ELEMENTS {
                    break;
                }

                // Strictly exclude password controls (`UIA_IsPasswordPropertyId == true`).
                let is_password = elem
                    .CurrentIsPassword()
                    .map(|b| b.as_bool())
                    .unwrap_or(false);
                if is_password {
                    // Never read value, never tag, and do not descend into password control.
                    continue;
                }

                let is_offscreen = elem
                    .CurrentIsOffscreen()
                    .map(|b| b.as_bool())
                    .unwrap_or(false);
                let rect = elem.CurrentBoundingRectangle().unwrap_or_default();
                let raw_w = (rect.right - rect.left).max(0) as f64;
                let raw_h = (rect.bottom - rect.top).max(0) as f64;

                let ct = elem
                    .CurrentControlType()
                    .unwrap_or(UIA_CONTROLTYPE_ID(0));
                let role = control_type_to_role(ct).to_string();
                let name = elem
                    .CurrentName()
                    .map(|b| b.to_string())
                    .unwrap_or_default();
                let enabled = elem
                    .CurrentIsEnabled()
                    .map(|b| b.as_bool())
                    .unwrap_or(true);
                let focused = elem
                    .CurrentHasKeyboardFocus()
                    .map(|b| b.as_bool())
                    .unwrap_or(false);

                let mut patterns = Vec::new();
                let mut value: Option<String> = None;

                if elem.GetCurrentPattern(UIA_InvokePatternId).is_ok() {
                    patterns.push("invoke".to_string());
                }
                if let Ok(unk) = elem.GetCurrentPattern(UIA_ValuePatternId) {
                    patterns.push("value".to_string());
                    if let Ok(vp) = unk.cast::<IUIAutomationValuePattern>() {
                        if let Ok(v) = vp.CurrentValue() {
                            let s = v.to_string();
                            if !s.is_empty() {
                                value = Some(s);
                            }
                        }
                    }
                }
                if elem.GetCurrentPattern(UIA_TogglePatternId).is_ok() {
                    patterns.push("toggle".to_string());
                }
                if elem.GetCurrentPattern(UIA_SelectionItemPatternId).is_ok() {
                    patterns.push("selection_item".to_string());
                }
                if elem.GetCurrentPattern(UIA_ScrollPatternId).is_ok() {
                    patterns.push("scroll".to_string());
                }

                let is_interactive = !patterns.is_empty()
                    || !name.is_empty()
                    || matches!(
                        role.as_str(),
                        "button" | "textbox" | "checkbox" | "radio" | "combobox" | "menuitem" | "link" | "tab"
                    );

                if !is_offscreen && raw_w > 1.0 && raw_h > 1.0 && is_interactive && depth > 0 {
                    let tag = format!("#{}", out.len() + 1);
                    out.push((
                        A11yElement {
                            tag,
                            role,
                            name,
                            value,
                            bounds: Bounds {
                                x: (rect.left as f64) / safe_scale,
                                y: (rect.top as f64) / safe_scale,
                                w: raw_w / safe_scale,
                                h: raw_h / safe_scale,
                            },
                            enabled,
                            focused,
                            is_password: false,
                            patterns,
                        },
                        elem.clone(),
                    ));
                }

                if depth < MAX_DEPTH {
                    if let Ok(mut child) = walker.GetFirstChildElement(&elem) {
                        loop {
                            queue.push_back((child.clone(), depth + 1));
                            match walker.GetNextSiblingElement(&child) {
                                Ok(next) => child = next,
                                Err(_) => break,
                            }
                        }
                    }
                }
            }

            Ok(out)
        }
    }

    pub fn walk_foreground_tree(hwnd: HWND, scale_factor: f64) -> Result<Vec<A11yElement>, DriverError> {
        let _com = ComMtaGuard::enter()?;
        let uia = create_uia()?;
        let items = collect_elements_with_uia(&uia, hwnd, scale_factor)?;
        Ok(items.into_iter().map(|(el, _)| el).collect())
    }

    fn resolve_target_element(
        uia: &IUIAutomation,
        hwnd: HWND,
        cmd: &CommandAction,
        scale_factor: f64,
    ) -> Result<IUIAutomationElement, DriverError> {
        let safe_scale = if scale_factor > 0.0 { scale_factor } else { 1.0 };
        if let Some(tag) = &cmd.target_tag {
            let items = collect_elements_with_uia(uia, hwnd, safe_scale)?;
            if let Some((_, elem)) = items.into_iter().find(|(el, _)| &el.tag == tag) {
                return Ok(elem);
            }
            return Err(DriverError::ActionFailed(format!(
                "UIA target tag {tag} not found (or excluded as password field)"
            )));
        }

        if let (Some(lx), Some(ly)) = (cmd.x, cmd.y) {
            let pt = POINT {
                x: (lx * safe_scale).round() as i32,
                y: (ly * safe_scale).round() as i32,
            };
            unsafe {
                let elem = uia
                    .ElementFromPoint(pt)
                    .map_err(|e| DriverError::ActionFailed(format!("ElementFromPoint: {e}")))?;
                let is_pw = elem
                    .CurrentIsPassword()
                    .map(|b| b.as_bool())
                    .unwrap_or(false);
                if is_pw {
                    return Err(DriverError::PasswordFieldBlocked);
                }
                return Ok(elem);
            }
        }

        unsafe {
            let mut target_pid = 0;
            let thread = GetWindowThreadProcessId(hwnd, Some(&mut target_pid));
            let elem = collect_elements_with_uia(uia,hwnd,safe_scale)?.into_iter().find(|(item,_)|item.focused).map(|(_,element)|element);
            let elem = if let Some(focused) = elem { focused } else {
                let mut info = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
                GetGUIThreadInfo(thread, &mut info).map_err(|_| DriverError::ActionFailed("No focused target control. Select a control in the application first.".into()))?;
                if info.hwndFocus.0.is_null() { return Err(DriverError::ActionFailed("No focused target control.".into())); }
                if info.hwndFocus!=hwnd && !windows::Win32::UI::WindowsAndMessaging::IsChild(hwnd,info.hwndFocus).as_bool(){return Err(DriverError::ActionFailed("The focused control belongs to another window. Choose a named control.".into()));}
                let focused = uia.ElementFromHandle(info.hwndFocus).map_err(|_| DriverError::ActionFailed("Target focus is unavailable.".into()))?;
                if focused.CurrentProcessId().ok() != Some(target_pid as i32) { return Err(DriverError::ActionFailed("Target focus changed.".into())); }
                focused
            };
            let is_pw = elem
                .CurrentIsPassword()
                .map(|b| b.as_bool())
                .unwrap_or(true);
            if is_pw {
                return Err(DriverError::PasswordFieldBlocked);
            }
            Ok(elem)
        }
    }

    fn resolve_post_target(hwnd: HWND, screen_pt: POINT) -> (HWND, LPARAM) {
        unsafe {
            let mut top_client = screen_pt;
            if ScreenToClient(hwnd, &mut top_client).as_bool() {
                let child = ChildWindowFromPointEx(hwnd, top_client, CWP_SKIPINVISIBLE);
                if !child.0.is_null() && child != hwnd {
                    let mut child_client = screen_pt;
                    if ScreenToClient(child, &mut child_client).as_bool() {
                        return (child, LPARAM(pack_client_lparam(child_client.x, child_client.y)));
                    }
                }
                return (hwnd, LPARAM(pack_client_lparam(top_client.x, top_client.y)));
            }
            (hwnd, LPARAM(0))
        }
    }

    fn resolve_screen_point(
        hwnd: HWND,
        cmd: &CommandAction,
        elem: Option<&IUIAutomationElement>,
        scale_factor: f64,
    ) -> POINT {
        let safe_scale = if scale_factor > 0.0 { scale_factor } else { 1.0 };
        if let (Some(lx), Some(ly)) = (cmd.x, cmd.y) {
            return POINT {
                x: (lx * safe_scale).round() as i32,
                y: (ly * safe_scale).round() as i32,
            };
        }
        if let Some(el) = elem {
            if let Ok(rect) = unsafe { el.CurrentBoundingRectangle() } {
                if rect.right > rect.left && rect.bottom > rect.top {
                    return POINT {
                        x: (rect.left + rect.right) / 2,
                        y: (rect.top + rect.bottom) / 2,
                    };
                }
            }
        }
        let mut wrect = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut wrect) }.is_ok() {
            return POINT {
                x: (wrect.left + wrect.right) / 2,
                y: (wrect.top + wrect.bottom) / 2,
            };
        }
        POINT { x: 0, y: 0 }
    }

    fn post_click_sequence(target: HWND, lparam: LPARAM, double_click: bool, right_click: bool) -> Result<(), DriverError> {
        unsafe {
            if right_click {
                PostMessageW(target, WM_RBUTTONDOWN, WPARAM(MK_RBUTTON_FLAG), lparam)
                    .map_err(|e| DriverError::ActionFailed(format!("PostMessageW WM_RBUTTONDOWN: {e}")))?;
                PostMessageW(target, WM_RBUTTONUP, WPARAM(0), lparam)
                    .map_err(|e| DriverError::ActionFailed(format!("PostMessageW WM_RBUTTONUP: {e}")))?;
                return Ok(());
            }
            if double_click {
                PostMessageW(target, WM_LBUTTONDBLCLK, WPARAM(MK_LBUTTON_FLAG), lparam)
                    .map_err(|e| DriverError::ActionFailed(format!("PostMessageW WM_LBUTTONDBLCLK: {e}")))?;
                PostMessageW(target, WM_LBUTTONUP, WPARAM(0), lparam)
                    .map_err(|e| DriverError::ActionFailed(format!("PostMessageW WM_LBUTTONUP: {e}")))?;
                return Ok(());
            }
            PostMessageW(target, WM_LBUTTONDOWN, WPARAM(MK_LBUTTON_FLAG), lparam)
                .map_err(|e| DriverError::ActionFailed(format!("PostMessageW WM_LBUTTONDOWN: {e}")))?;
            PostMessageW(target, WM_LBUTTONUP, WPARAM(0), lparam)
                .map_err(|e| DriverError::ActionFailed(format!("PostMessageW WM_LBUTTONUP: {e}")))?;
        }
        Ok(())
    }

    fn post_wm_char_text(target: HWND, text: &str) -> Result<(), DriverError> {
        for ch in text.encode_utf16() {
            unsafe {
                PostMessageW(target, WM_CHAR, WPARAM(ch as usize), LPARAM(0)).map_err(|e| {
                    DriverError::ActionFailed(format!("PostMessageW WM_CHAR: {e}"))
                })?;
            }
        }
        Ok(())
    }

    /// Executes an action in `Background` mode via UIA patterns first, with posted Win32 message fallback
    /// (`WM_LBUTTONDOWN`/`WM_LBUTTONUP`/`WM_CHAR`/`WM_KEYDOWN`/`WM_MOUSEWHEEL`) without moving the cursor.
    pub fn execute_background_uia(
        hwnd: HWND,
        cmd: &CommandAction,
        scale_factor: f64,
    ) -> Result<ActionOutcome, DriverError> {
        match cmd.kind {
            CommandKind::Wait => {
                std::thread::sleep(std::time::Duration::from_millis(cmd.ms.unwrap_or(100)));
                return Ok(ActionOutcome {
                    executed: true,
                    message: "wait completed".to_string(),
                    human_takeover: false,
                });
            }
            CommandKind::Say | CommandKind::Done | CommandKind::Abort => {
                return Ok(ActionOutcome {
                    executed: true,
                    message: format!("control action {:?} completed", cmd.kind),
                    human_takeover: false,
                });
            }
            _ => {}
        }

        let _com = ComMtaGuard::enter()?;
        let uia = create_uia()?;
        let elem = match resolve_target_element(&uia, hwnd, cmd, scale_factor) {
            Ok(el) => Some(el),
            Err(DriverError::PasswordFieldBlocked) => {
                return Err(DriverError::PasswordFieldBlocked);
            }
            Err(err) => {
                // Allow raw coordinate / Key / Scroll fallbacks via PostMessageW when non-password.
                if (cmd.x.is_some() && cmd.y.is_some() && cmd.target_tag.is_none())
                    || matches!(cmd.kind, CommandKind::Scroll)
                {
                    None
                } else {
                    return Err(err);
                }
            }
        };

        unsafe {
            if let Some(ref el) = elem {
                if el.CurrentIsPassword().map(|b| b.as_bool()).unwrap_or(false) {
                    return Err(DriverError::PasswordFieldBlocked);
                }
            }

            let screen_pt = resolve_screen_point(hwnd, cmd, elem.as_ref(), scale_factor);
            let (post_hwnd, post_lparam) = resolve_post_target(hwnd, screen_pt);

            match cmd.kind {
                CommandKind::Click | CommandKind::DoubleClick | CommandKind::Invoke => {
                    if let Some(ref el) = elem {
                        if cmd.kind != CommandKind::DoubleClick {
                            if let Ok(unk) = el.GetCurrentPattern(UIA_InvokePatternId) {
                                let inv: IUIAutomationInvokePattern = unk.cast().map_err(|e| {
                                    DriverError::ActionFailed(format!("InvokePattern cast: {e}"))
                                })?;
                                inv.Invoke().map_err(|e| {
                                    DriverError::ActionFailed(format!("InvokePattern::Invoke: {e}"))
                                })?;
                                return Ok(ActionOutcome {
                                    executed: true,
                                    message: "invoked via UIA InvokePattern".to_string(),
                                    human_takeover: false,
                                });
                            }
                            if let Ok(unk) = el.GetCurrentPattern(UIA_TogglePatternId) {
                                let tog: IUIAutomationTogglePattern = unk.cast().map_err(|e| {
                                    DriverError::ActionFailed(format!("TogglePattern cast: {e}"))
                                })?;
                                tog.Toggle().map_err(|e| {
                                    DriverError::ActionFailed(format!("TogglePattern::Toggle: {e}"))
                                })?;
                                return Ok(ActionOutcome {
                                    executed: true,
                                    message: "toggled via UIA TogglePattern".to_string(),
                                    human_takeover: false,
                                });
                            }
                            if let Ok(unk) = el.GetCurrentPattern(UIA_SelectionItemPatternId) {
                                let sel: IUIAutomationSelectionItemPattern =
                                    unk.cast().map_err(|e| {
                                        DriverError::ActionFailed(format!(
                                            "SelectionItemPattern cast: {e}"
                                        ))
                                    })?;
                                sel.Select().map_err(|e| {
                                    DriverError::ActionFailed(format!(
                                        "SelectionItemPattern::Select: {e}"
                                    ))
                                })?;
                                return Ok(ActionOutcome {
                                    executed: true,
                                    message: "selected via UIA SelectionItemPattern".to_string(),
                                    human_takeover: false,
                                });
                            }
                        }
                    }

                    post_click_sequence(
                        post_hwnd,
                        post_lparam,
                        cmd.kind == CommandKind::DoubleClick,
                        false,
                    )?;
                    Ok(ActionOutcome {
                        executed: true,
                        message: "clicked via posted background Win32 window message".to_string(),
                        human_takeover: false,
                    })
                }
                CommandKind::RightClick => {
                    post_click_sequence(post_hwnd, post_lparam, false, true)?;
                    Ok(ActionOutcome {
                        executed: true,
                        message: "right-clicked via posted background Win32 window message"
                            .to_string(),
                        human_takeover: false,
                    })
                }
                CommandKind::SetValue | CommandKind::Type => {
                    let text = cmd.text.as_deref().unwrap_or("");
                    if let Some(ref el) = elem {
                        if let Ok(unk) = el.GetCurrentPattern(UIA_ValuePatternId) {
                            let vp: IUIAutomationValuePattern = unk.cast().map_err(|e| {
                                DriverError::ActionFailed(format!("ValuePattern cast: {e}"))
                            })?;
                            let bstr = BSTR::from(text);
                            vp.SetValue(&bstr).map_err(|e| {
                                DriverError::ActionFailed(format!("ValuePattern::SetValue: {e}"))
                            })?;
                            return Ok(ActionOutcome {
                                executed: true,
                                message: "set value via UIA ValuePattern".to_string(),
                                human_takeover: false,
                            });
                        }
                    }
                    post_wm_char_text(post_hwnd, text)?;
                    Ok(ActionOutcome {
                        executed: true,
                        message: "typed text via posted WM_CHAR background message".to_string(),
                        human_takeover: false,
                    })
                }
                CommandKind::Key => {
                    let key_name = cmd.key.as_deref().unwrap_or("");
                    let vk = map_named_key_to_vk(key_name).ok_or_else(|| {
                        DriverError::ActionFailed(format!(
                            "unsupported key {key_name:?} for background WM_KEYDOWN"
                        ))
                    })?;
                    PostMessageW(post_hwnd, WM_KEYDOWN, WPARAM(vk as usize), LPARAM(0)).map_err(
                        |e| DriverError::ActionFailed(format!("PostMessageW WM_KEYDOWN: {e}")),
                    )?;
                    PostMessageW(post_hwnd, WM_KEYUP, WPARAM(vk as usize), LPARAM(0xC000_0001u32 as isize))
                        .map_err(|e| DriverError::ActionFailed(format!("PostMessageW WM_KEYUP: {e}")))?;
                    Ok(ActionOutcome {
                        executed: true,
                        message: format!("sent key {key_name} via posted WM_KEYDOWN"),
                        human_takeover: false,
                    })
                }
                CommandKind::Focus => {
                    Err(DriverError::UnsupportedMode("A focus change may interrupt your work. Use a named field or Drive mode.".into()))
                }
                CommandKind::Scroll => {
                    let dy = cmd.delta_y.unwrap_or(1);
                    if let Some(ref el) = elem {
                        if let Ok(unk) = el.GetCurrentPattern(UIA_ScrollPatternId) {
                            let sp: IUIAutomationScrollPattern = unk.cast().map_err(|e| {
                                DriverError::ActionFailed(format!("ScrollPattern cast: {e}"))
                            })?;
                            let vert = if dy > 0 {
                                ScrollAmount_SmallIncrement
                            } else if dy < 0 {
                                ScrollAmount_SmallDecrement
                            } else {
                                ScrollAmount_NoAmount
                            };
                            let steps = dy.unsigned_abs().clamp(1, 10);
                            for _ in 0..steps {
                                sp.Scroll(ScrollAmount_NoAmount, vert).map_err(|e| {
                                    DriverError::ActionFailed(format!("ScrollPattern::Scroll: {e}"))
                                })?;
                            }
                            return Ok(ActionOutcome {
                                executed: true,
                                message: format!("scrolled {dy} via UIA ScrollPattern"),
                                human_takeover: false,
                            });
                        }
                    }
                    // Win32 WM_MOUSEWHEEL uses positive wheel delta for up and negative for down.
                    let wheel_delta = ((-dy) * 120) as i16 as u16;
                    let wparam = ((wheel_delta as usize) << 16) as usize;
                    PostMessageW(post_hwnd, WM_MOUSEWHEEL, WPARAM(wparam), post_lparam).map_err(
                        |e| DriverError::ActionFailed(format!("PostMessageW WM_MOUSEWHEEL: {e}")),
                    )?;
                    Ok(ActionOutcome {
                        executed: true,
                        message: format!("scrolled {dy} via posted WM_MOUSEWHEEL"),
                        human_takeover: false,
                    })
                }
                other => Err(DriverError::UnsupportedMode(format!(
                    "command {other:?} requires Drive mode or is not supported in Background mode"
                ))),
            }
        }
    }
}

#[cfg(target_os = "windows")]
pub use imp::*;

#[cfg(test)]
mod tests {
    use super::{map_named_key_to_vk, pack_client_lparam};

    #[test]
    fn test_pack_client_lparam_and_vk_mapping() {
        assert_eq!(pack_client_lparam(120, 45), (45isize << 16) | 120);
        assert_eq!(map_named_key_to_vk("enter"), Some(0x0D));
        assert_eq!(map_named_key_to_vk("ESC"), Some(0x1B));
        assert_eq!(map_named_key_to_vk("tab"), Some(0x09));
        assert_eq!(map_named_key_to_vk("a"), Some(b'A' as u16));
        assert_eq!(map_named_key_to_vk("ctrl+shift+p"), None);
    }
}
