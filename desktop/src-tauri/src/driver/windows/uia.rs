use crate::driver::{ActionOutcome, DriverError};
use crate::protocol::{A11yElement, Bounds, CommandAction, CommandKind};

#[cfg(target_os = "windows")]
mod imp {
    use super::*;
    use std::collections::VecDeque;
    use windows::core::{Interface, BSTR};
    use windows::Win32::Foundation::{HWND, POINT, RPC_E_CHANGED_MODE, S_FALSE, S_OK};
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
            let elem = uia
                .GetFocusedElement()
                .map_err(|e| DriverError::ActionFailed(format!("GetFocusedElement: {e}")))?;
            let is_pw = elem
                .CurrentIsPassword()
                .map(|b| b.as_bool())
                .unwrap_or(false);
            if is_pw {
                return Err(DriverError::PasswordFieldBlocked);
            }
            Ok(elem)
        }
    }

    /// Executes an action in `Background` mode strictly via UIA patterns without moving the OS cursor.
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
        let elem = resolve_target_element(&uia, hwnd, cmd, scale_factor)?;

        unsafe {
            if elem.CurrentIsPassword().map(|b| b.as_bool()).unwrap_or(false) {
                return Err(DriverError::PasswordFieldBlocked);
            }

            match cmd.kind {
                CommandKind::Click | CommandKind::DoubleClick | CommandKind::Invoke => {
                    if let Ok(unk) = elem.GetCurrentPattern(UIA_InvokePatternId) {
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
                    if let Ok(unk) = elem.GetCurrentPattern(UIA_TogglePatternId) {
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
                    if let Ok(unk) = elem.GetCurrentPattern(UIA_SelectionItemPatternId) {
                        let sel: IUIAutomationSelectionItemPattern = unk.cast().map_err(|e| {
                            DriverError::ActionFailed(format!("SelectionItemPattern cast: {e}"))
                        })?;
                        sel.Select().map_err(|e| {
                            DriverError::ActionFailed(format!("SelectionItemPattern::Select: {e}"))
                        })?;
                        return Ok(ActionOutcome {
                            executed: true,
                            message: "selected via UIA SelectionItemPattern".to_string(),
                            human_takeover: false,
                        });
                    }
                    // Fallback: focus element without touching cursor
                    let _ = elem.SetFocus();
                    Ok(ActionOutcome {
                        executed: false,
                        message: "element has no Invoke/Toggle/SelectionItem UIA pattern in background mode".to_string(),
                        human_takeover: false,
                    })
                }
                CommandKind::SetValue | CommandKind::Type => {
                    let text = cmd.text.as_deref().unwrap_or("");
                    if let Ok(unk) = elem.GetCurrentPattern(UIA_ValuePatternId) {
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
                    Err(DriverError::ActionFailed(
                        "element does not support UIA ValuePattern in background mode".to_string(),
                    ))
                }
                CommandKind::Focus => {
                    elem.SetFocus()
                        .map_err(|e| DriverError::ActionFailed(format!("SetFocus: {e}")))?;
                    Ok(ActionOutcome {
                        executed: true,
                        message: "focused element via UIA SetFocus".to_string(),
                        human_takeover: false,
                    })
                }
                CommandKind::Scroll => {
                    let dy = cmd.delta_y.unwrap_or(1);
                    if let Ok(unk) = elem.GetCurrentPattern(UIA_ScrollPatternId) {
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
                    Err(DriverError::ActionFailed(
                        "element does not support UIA ScrollPattern".to_string(),
                    ))
                }
                other => Err(DriverError::UnsupportedMode(format!(
                    "command {other:?} requires Drive mode or is not supported via UIA Background patterns"
                ))),
            }
        }
    }
}

#[cfg(target_os = "windows")]
pub use imp::*;
