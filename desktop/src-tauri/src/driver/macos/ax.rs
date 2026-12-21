use crate::driver::filter_and_tag_a11y_elements;
#[cfg(target_os = "macos")]
use crate::driver::{ActionOutcome, DriverError};
use crate::protocol::{A11yElement, Bounds};
#[cfg(target_os = "macos")]
use crate::protocol::{CommandAction, CommandKind};

/// Determines whether an AXUIElement is a password control (`AXSecureTextField` role or subrole).
pub fn is_ax_password_control(role: &str, subrole: Option<&str>) -> bool {
    role == "AXSecureTextField" || subrole == Some("AXSecureTextField")
}

pub fn map_ax_role(ax_role: &str) -> &'static str {
    match ax_role {
        "AXButton" => "button",
        "AXTextField" | "AXTextArea" | "AXSearchField" => "textbox",
        "AXCheckBox" => "checkbox",
        "AXRadioButton" => "radio",
        "AXPopUpButton" | "AXComboBox" => "combobox",
        "AXMenuItem" => "menuitem",
        "AXTab" | "AXTabGroup" => "tab",
        "AXRow" | "AXCell" => "listitem",
        "AXLink" => "link",
        "AXScrollBar" | "AXScrollArea" => "scrollbar",
        "AXSlider" => "slider",
        "AXStaticText" => "text",
        "AXWindow" => "window",
        _ => "element",
    }
}

#[derive(Debug, Clone)]
pub struct RawAxNode {
    pub role: String,
    pub subrole: Option<String>,
    pub title: String,
    pub value: Option<String>,
    pub bounds: Bounds,
    pub enabled: bool,
    pub focused: bool,
    pub actions: Vec<String>,
}

/// Converts raw AX nodes into sanitized `A11yElement` entries, strictly excluding
/// `AXSecureTextField` elements and zeroing out password values.
pub fn filter_ax_candidates(nodes: Vec<RawAxNode>) -> Vec<A11yElement> {
    let raw_elements: Vec<A11yElement> = nodes
        .into_iter()
        .filter(|n| !is_ax_password_control(&n.role, n.subrole.as_deref()))
        .filter(|n| n.bounds.w > 1.0 && n.bounds.h > 1.0)
        .map(|n| {
            let mut patterns = Vec::new();
            if n.actions.iter().any(|a| a == "AXPress") {
                patterns.push("invoke".to_string());
            }
            if n.role == "AXTextField" || n.role == "AXTextArea" || n.role == "AXSearchField" {
                patterns.push("value".to_string());
            }
            if n.role == "AXScrollArea" || n.role == "AXScrollBar" {
                patterns.push("scroll".to_string());
            }
            A11yElement {
                tag: String::new(),
                role: map_ax_role(&n.role).to_string(),
                name: n.title,
                value: n.value,
                bounds: n.bounds,
                enabled: n.enabled,
                focused: n.focused,
                is_password: false,
                patterns,
            }
        })
        .collect();
    filter_and_tag_a11y_elements(raw_elements)
}

#[cfg(target_os = "macos")]
mod imp {
    use super::*;
    use core_foundation::array::{CFArrayGetCount, CFArrayGetValueAtIndex, CFArrayRef};
    use core_foundation::base::{CFRelease, CFTypeRef, TCFType};
    use core_foundation::boolean::CFBoolean;
    use core_foundation::string::{CFString, CFStringRef};
    use core_graphics::geometry::{CGPoint, CGSize};
    use std::collections::VecDeque;
    use std::ffi::c_void;

    type AXUIElementRef = *const c_void;
    type AXValueRef = *const c_void;
    type AXError = i32;

    const K_AX_ERROR_SUCCESS: AXError = 0;
    const K_AX_VALUE_CGPOINT_TYPE: u32 = 1;
    const K_AX_VALUE_CGSIZE_TYPE: u32 = 2;
    const MAX_AX_ELEMENTS: usize = 120;
    const MAX_AX_DEPTH: usize = 12;

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn AXIsProcessTrusted() -> bool;
        fn AXUIElementCreateApplication(pid: i32) -> AXUIElementRef;
        fn AXUIElementCopyAttributeValue(
            element: AXUIElementRef,
            attribute: CFStringRef,
            value: *mut CFTypeRef,
        ) -> AXError;
        fn AXUIElementSetAttributeValue(
            element: AXUIElementRef,
            attribute: CFStringRef,
            value: CFTypeRef,
        ) -> AXError;
        fn AXUIElementPerformAction(element: AXUIElementRef, action: CFStringRef) -> AXError;
        fn AXUIElementCopyActionNames(
            element: AXUIElementRef,
            names: *mut CFArrayRef,
        ) -> AXError;
        fn AXValueGetValue(
            value: AXValueRef,
            the_type: u32,
            value_ptr: *mut c_void,
        ) -> bool;
        fn CFRetain(cf: CFTypeRef) -> CFTypeRef;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFGetTypeID(cf: CFTypeRef) -> usize;
        fn CFStringGetTypeID() -> usize;
        fn CFBooleanGetTypeID() -> usize;
    }

    pub fn is_accessibility_trusted() -> bool {
        unsafe { AXIsProcessTrusted() }
    }

    unsafe fn copy_ax_attr_string(elem: AXUIElementRef, attr: &str) -> Option<String> {
        let cf_attr = CFString::new(attr);
        let mut out: CFTypeRef = std::ptr::null();
        if AXUIElementCopyAttributeValue(elem, cf_attr.as_concrete_TypeRef(), &mut out)
            == K_AX_ERROR_SUCCESS
            && !out.is_null()
        {
            if CFGetTypeID(out) == CFStringGetTypeID() {
                let s = CFString::wrap_under_create_rule(out as CFStringRef).to_string();
                return Some(s);
            }
            CFRelease(out);
        }
        None
    }

    unsafe fn copy_ax_attr_bool(elem: AXUIElementRef, attr: &str) -> Option<bool> {
        let cf_attr = CFString::new(attr);
        let mut out: CFTypeRef = std::ptr::null();
        if AXUIElementCopyAttributeValue(elem, cf_attr.as_concrete_TypeRef(), &mut out)
            == K_AX_ERROR_SUCCESS
            && !out.is_null()
        {
            if CFGetTypeID(out) == CFBooleanGetTypeID() {
                let b = CFBoolean::wrap_under_create_rule(out as _);
                return Some(bool::from(b));
            }
            CFRelease(out);
        }
        None
    }

    unsafe fn copy_ax_bounds(elem: AXUIElementRef) -> Option<Bounds> {
        let pos_attr = CFString::new("AXPosition");
        let size_attr = CFString::new("AXSize");
        let mut pos_ref: CFTypeRef = std::ptr::null();
        let mut size_ref: CFTypeRef = std::ptr::null();
        if AXUIElementCopyAttributeValue(elem, pos_attr.as_concrete_TypeRef(), &mut pos_ref)
            != K_AX_ERROR_SUCCESS
            || pos_ref.is_null()
        {
            return None;
        }
        if AXUIElementCopyAttributeValue(elem, size_attr.as_concrete_TypeRef(), &mut size_ref)
            != K_AX_ERROR_SUCCESS
            || size_ref.is_null()
        {
            CFRelease(pos_ref);
            return None;
        }
        let mut pt = CGPoint::new(0.0, 0.0);
        let mut sz = CGSize::new(0.0, 0.0);
        let ok_pt = AXValueGetValue(pos_ref, K_AX_VALUE_CGPOINT_TYPE, &mut pt as *mut _ as *mut c_void);
        let ok_sz = AXValueGetValue(size_ref, K_AX_VALUE_CGSIZE_TYPE, &mut sz as *mut _ as *mut c_void);
        CFRelease(pos_ref);
        CFRelease(size_ref);
        if ok_pt && ok_sz {
            Some(Bounds {
                x: pt.x,
                y: pt.y,
                w: sz.width.max(0.0),
                h: sz.height.max(0.0),
            })
        } else {
            None
        }
    }

    unsafe fn copy_ax_actions(elem: AXUIElementRef) -> Vec<String> {
        let mut arr: CFArrayRef = std::ptr::null();
        let mut out = Vec::new();
        if AXUIElementCopyActionNames(elem, &mut arr) == K_AX_ERROR_SUCCESS && !arr.is_null() {
            let count = CFArrayGetCount(arr);
            for i in 0..count {
                let s_ref = CFArrayGetValueAtIndex(arr, i) as CFStringRef;
                if !s_ref.is_null() {
                    out.push(CFString::wrap_under_get_rule(s_ref).to_string());
                }
            }
            CFRelease(arr as CFTypeRef);
        }
        out
    }

    struct OwnedAx(AXUIElementRef);
    impl Drop for OwnedAx {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CFRelease(self.0 as CFTypeRef) }
            }
        }
    }

    fn collect_ax_nodes(pid: u32) -> Result<Vec<(A11yElement, OwnedAx)>, DriverError> {
        unsafe {
            let app = AXUIElementCreateApplication(pid as i32);
            if app.is_null() {
                return Err(DriverError::CaptureFailed(format!(
                    "AXUIElementCreateApplication failed for pid {pid}"
                )));
            }
            let mut queue: VecDeque<(OwnedAx, usize)> = VecDeque::new();
            queue.push_back((OwnedAx(app), 0));

            let mut collected = Vec::new();
            let children_attr = CFString::new("AXChildren");

            while let Some((node, depth)) = queue.pop_front() {
                if collected.len() >= MAX_AX_ELEMENTS {
                    break;
                }
                let role = copy_ax_attr_string(node.0, "AXRole").unwrap_or_default();
                let subrole = copy_ax_attr_string(node.0, "AXSubrole");
                // Strictly exclude AXSecureTextField password controls
                if is_ax_password_control(&role, subrole.as_deref()) {
                    continue;
                }

                let title = copy_ax_attr_string(node.0, "AXTitle")
                    .or_else(|| copy_ax_attr_string(node.0, "AXDescription"))
                    .unwrap_or_default();
                let value = copy_ax_attr_string(node.0, "AXValue");
                let enabled = copy_ax_attr_bool(node.0, "AXEnabled").unwrap_or(true);
                let focused = copy_ax_attr_bool(node.0, "AXFocused").unwrap_or(false);
                let bounds = copy_ax_bounds(node.0).unwrap_or(Bounds {
                    x: 0.0,
                    y: 0.0,
                    w: 0.0,
                    h: 0.0,
                });
                let actions = copy_ax_actions(node.0);

                if depth > 0 && bounds.w > 1.0 && bounds.h > 1.0 && (!title.is_empty() || !actions.is_empty()) {
                    let mut patterns = Vec::new();
                    if actions.iter().any(|a| a == "AXPress") {
                        patterns.push("invoke".to_string());
                    }
                    if matches!(role.as_str(), "AXTextField" | "AXTextArea" | "AXSearchField") {
                        patterns.push("value".to_string());
                    }
                    let tag = format!("#{}", collected.len() + 1);
                    CFRetain(node.0 as CFTypeRef);
                    collected.push((
                        A11yElement {
                            tag,
                            role: map_ax_role(&role).to_string(),
                            name: title,
                            value,
                            bounds,
                            enabled,
                            focused,
                            is_password: false,
                            patterns,
                        },
                        OwnedAx(node.0),
                    ));
                }

                if depth < MAX_AX_DEPTH {
                    let mut children_ref: CFTypeRef = std::ptr::null();
                    if AXUIElementCopyAttributeValue(
                        node.0,
                        children_attr.as_concrete_TypeRef(),
                        &mut children_ref,
                    ) == K_AX_ERROR_SUCCESS
                        && !children_ref.is_null()
                    {
                        let arr = children_ref as CFArrayRef;
                        let count = CFArrayGetCount(arr);
                        for i in 0..count {
                            let child = CFArrayGetValueAtIndex(arr, i) as AXUIElementRef;
                            if !child.is_null() {
                                CFRetain(child as CFTypeRef);
                                queue.push_back((OwnedAx(child), depth + 1));
                            }
                        }
                        CFRelease(children_ref);
                    }
                }
            }

            Ok(collected)
        }
    }

    pub fn walk_ax_tree(pid: u32) -> Result<Vec<A11yElement>, DriverError> {
        let items = collect_ax_nodes(pid)?;
        Ok(items.into_iter().map(|(el, _)| el).collect())
    }

    /// Executes `Background` mode actions via AXUIElement (`AXPress`, `AXSetAttributeValue`)
    /// without moving the OS mouse cursor.
    pub fn execute_background_ax(pid: u32, cmd: &CommandAction) -> Result<ActionOutcome, DriverError> {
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

        if matches!(cmd.kind, CommandKind::Key | CommandKind::Hotkey | CommandKind::Scroll) {
            let items = collect_ax_nodes(pid)?;
            if cmd.kind != CommandKind::Scroll && !items.iter().any(|(element, _)| element.focused) {
                return Err(DriverError::ActionFailed("No safe focused accessibility control; select the target first.".into()));
            }
            return super::super::input::execute_background_cgevent(pid, cmd);
        }

        let items = collect_ax_nodes(pid)?;
        let target_node = if let Some(tag) = &cmd.target_tag {
            items
                .into_iter()
                .find(|(el, _)| &el.tag == tag)
                .map(|(_, node)| node)
                .ok_or_else(|| {
                    DriverError::ActionFailed(format!(
                        "AX target tag {tag} not found (or excluded as AXSecureTextField)"
                    ))
                })?
        } else {
            items
                .into_iter()
                .find(|(el, _)| el.focused)
                .map(|(_, node)| node)
                .ok_or_else(|| DriverError::ActionFailed("no focused AX element".into()))?
        };

        unsafe {
            match cmd.kind {
                CommandKind::Click | CommandKind::DoubleClick | CommandKind::Invoke => {
                    let press = CFString::new("AXPress");
                    let err = AXUIElementPerformAction(target_node.0, press.as_concrete_TypeRef());
                    if err != K_AX_ERROR_SUCCESS {
                        return Err(DriverError::ActionFailed(format!(
                            "AXPress failed with AXError {err}"
                        )));
                    }
                    Ok(ActionOutcome {
                        executed: true,
                        message: "invoked via AXPress".to_string(),
                        human_takeover: false,
                    })
                }
                CommandKind::SetValue | CommandKind::Type => {
                    let text = cmd.text.as_deref().unwrap_or("");
                    let attr = CFString::new("AXValue");
                    let val = CFString::new(text);
                    let err = AXUIElementSetAttributeValue(
                        target_node.0,
                        attr.as_concrete_TypeRef(),
                        val.as_concrete_TypeRef() as CFTypeRef,
                    );
                    if err != K_AX_ERROR_SUCCESS {
                        return Err(DriverError::ActionFailed(format!(
                            "AXSetAttributeValue(AXValue) failed with AXError {err}"
                        )));
                    }
                    Ok(ActionOutcome {
                        executed: true,
                        message: "set value via AXUIElement".to_string(),
                        human_takeover: false,
                    })
                }
                CommandKind::Focus => {
                    let attr = CFString::new("AXFocused");
                    let val = CFBoolean::true_value();
                    let err = AXUIElementSetAttributeValue(
                        target_node.0,
                        attr.as_concrete_TypeRef(),
                        val.as_CFTypeRef(),
                    );
                    if err != K_AX_ERROR_SUCCESS {
                        return Err(DriverError::ActionFailed(format!(
                            "AXSetAttributeValue(AXFocused) failed with AXError {err}"
                        )));
                    }
                    Ok(ActionOutcome {
                        executed: true,
                        message: "focused via AXUIElement".to_string(),
                        human_takeover: false,
                    })
                }
                other => Err(DriverError::UnsupportedMode(format!(
                    "command {other:?} requires Drive mode on macOS"
                ))),
            }
        }
    }
}

#[cfg(target_os = "macos")]
pub use imp::*;
