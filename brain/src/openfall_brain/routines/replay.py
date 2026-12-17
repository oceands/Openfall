"""Semantic element-role routine replay with live safety policy enforcement."""

from __future__ import annotations

import re
from typing import Any

from openfall_brain.routines.store import RoutineStore


class SemanticTargetNotFoundError(LookupError):
    """Raised when a routine step cannot be matched semantically to any live A11y element."""


_ROLE_ALIASES: dict[str, set[str]] = {
    "button": {"button", "push_button", "pushbutton", "axbutton"},
    "textbox": {"textbox", "text_field", "textfield", "edit", "input", "axtextfield"},
    "checkbox": {"checkbox", "check_box", "axcheckbox"},
    "menuitem": {"menuitem", "menu_item", "axmenuitem"},
    "tab": {"tab", "tabitem", "tab_item", "axradiobutton"},
    "link": {"link", "hyperlink", "axlink"},
    "listitem": {"listitem", "list_item", "axrow"},
}

_MUTATING_KINDS = frozenset(
    {
        "click",
        "double_click",
        "right_click",
        "type",
        "key",
        "hotkey",
        "scroll",
        "focus",
        "invoke",
        "set_value",
        "shell",
        "open_app",
    }
)


def _normalize_role(role: str) -> str:
    return role.strip().lower().replace("-", "_").replace(" ", "_")


def _roles_compatible(expected_role: str, actual_role: str) -> bool:
    exp = _normalize_role(expected_role)
    act = _normalize_role(actual_role)
    if not exp:
        return True
    if exp == act:
        return True
    for group in _ROLE_ALIASES.values():
        if exp in group and act in group:
            return True
    return False


def _tokenize(text: str) -> set[str]:
    return {tok for tok in re.split(r"[^a-z0-9]+", text.lower()) if tok}


def match_semantic_element(
    target_spec: dict[str, Any],
    a11y_elements: list[dict[str, Any]],
) -> dict[str, Any] | None:
    """Match a semantic target (`role`, `name`, `patterns`) against live A11y elements.

    Never uses hardcoded pixel coordinates to pick an element.
    """
    expected_role = str(target_spec.get("role") or "").strip()
    expected_name = str(target_spec.get("name") or "").strip()
    expected_patterns = [
        str(p).strip().lower()
        for p in (target_spec.get("patterns") or [])
        if str(p).strip()
    ]

    best_elem: dict[str, Any] | None = None
    best_score = -1.0

    for elem in a11y_elements:
        if not isinstance(elem, dict):
            continue
        if not expected_role and not expected_name and not expected_patterns:
            continue

        actual_role = str(elem.get("role") or "")
        if expected_role and not _roles_compatible(expected_role, actual_role):
            continue

        actual_patterns = {str(p).strip().lower() for p in (elem.get("patterns") or []) if str(p).strip()}
        if expected_patterns:
            if not set(expected_patterns).issubset(actual_patterns):
                continue

        score = 0.0
        if expected_role:
            score += 30.0
        if expected_patterns:
            score += 20.0 * len(expected_patterns)

        actual_name = str(elem.get("name") or "").strip()
        if expected_name:
            exp_low = expected_name.lower()
            act_low = actual_name.lower()
            if act_low == exp_low:
                score += 100.0
            elif exp_low in act_low or (act_low and act_low in exp_low):
                score += 60.0
            else:
                exp_toks = _tokenize(expected_name)
                act_toks = _tokenize(actual_name)
                overlap = exp_toks & act_toks
                if not overlap:
                    continue
                score += 40.0 * (len(overlap) / max(len(exp_toks), len(act_toks)))

        if elem.get("enabled", True):
            score += 15.0
        else:
            score -= 25.0
        if elem.get("focused", False):
            score += 5.0

        if score > best_score:
            best_score = score
            best_elem = elem

    return best_elem


def _extract_target_spec(step: dict[str, Any]) -> dict[str, Any] | None:
    target = step.get("target")
    if isinstance(target, dict) and any(target.get(k) for k in ("role", "name", "patterns")):
        return {
            "role": target.get("role"),
            "name": target.get("name"),
            "patterns": target.get("patterns") or [],
        }
    if any(step.get(k) for k in ("role", "name", "patterns", "target_role", "target_name", "target_patterns")):
        return {
            "role": step.get("target_role") or step.get("role"),
            "name": step.get("target_name") or step.get("name"),
            "patterns": step.get("target_patterns") or step.get("patterns") or [],
        }
    return None


def _build_command_from_step(
    step: dict[str, Any],
    matched: dict[str, Any] | None,
) -> dict[str, Any]:
    kind = str(step.get("kind") or "").strip()
    if not kind:
        raise ValueError("Routine step missing required 'kind'")

    cmd: dict[str, Any] = {"kind": kind}
    for field in ("text", "key", "keys", "delta_x", "delta_y", "app_name", "command", "ms"):
        if step.get(field) is not None:
            cmd[field] = step[field]

    if matched is not None and matched.get("tag"):
        cmd["target_tag"] = str(matched["tag"])
    return cmd


def _evaluate_policy(
    policy: Any,
    command: dict[str, Any],
    mode: Any,
    matched_element: dict[str, Any] | None,
    a11y_elements: list[dict[str, Any]],
    *,
    active_app: str = "",
) -> dict[str, Any]:
    mode_val = mode.value if hasattr(mode, "value") else str(mode)

    try:
        from openfall_brain.safety.policy import SafetyContext

        ctx = SafetyContext(
            active_app=active_app,
            target_name=str(matched_element.get("name") or "") if matched_element else "",
            target_role=str(matched_element.get("role") or "") if matched_element else "",
            target_is_password=bool(matched_element.get("is_password", False)) if matched_element else False,
        )
    except Exception:
        ctx = {
            "active_app": active_app,
            "elements": a11y_elements,
            "target_element": matched_element,
        }

    # Try standard SafetyPolicy methods produced by Phase 1.
    for method_name in ("evaluate_action", "evaluate_command", "evaluate", "check_command"):
        fn = getattr(policy, method_name, None)
        if callable(fn):
            try:
                res = fn(command, mode, ctx)
            except TypeError:
                try:
                    res = fn(command, mode)
                except TypeError:
                    res = fn(command=command, mode=mode, context=ctx)
            if isinstance(res, dict):
                return {
                    "allowed": bool(res.get("allowed", True)),
                    "requires_confirm": bool(res.get("requires_confirm", False)),
                    "risk_category": res.get("risk_category"),
                    "reason": str(res.get("reason") or ""),
                }
            return {
                "allowed": bool(getattr(res, "allowed", True)),
                "requires_confirm": bool(getattr(res, "requires_confirm", False)),
                "risk_category": getattr(res, "risk_category", None),
                "reason": str(getattr(res, "reason", "")),
            }

    # Fallback via LiveToolGate-style evaluate_tool_call if policy exposes it.
    eval_tool = getattr(policy, "evaluate_tool_call", None)
    if callable(eval_tool):
        res = eval_tool("act", command, mode, ctx)
        return {
            "allowed": bool(getattr(res, "allowed", True)),
            "requires_confirm": bool(getattr(res, "requires_confirm", False)),
            "risk_category": getattr(res, "risk_category", None),
            "reason": str(getattr(res, "reason", "")),
        }

    # Minimal fail-closed fallback if a custom stub policy has none of those methods.
    if mode_val == "guide" and command.get("kind") in _MUTATING_KINDS:
        return {
            "allowed": False,
            "requires_confirm": False,
            "risk_category": None,
            "reason": "Guide mode refuses mutating actions",
        }
    return {
        "allowed": True,
        "requires_confirm": False,
        "risk_category": None,
        "reason": "ok",
    }


def replay_routine(
    name: str,
    a11y_elements: list[dict[str, Any]],
    mode: Any,
    policy: Any,
    store: RoutineStore | None = None,
) -> list[dict[str, Any]]:
    """Replay a named routine using semantic element-role matching and safety policy gating."""
    active_store = store or RoutineStore()
    routine = active_store.get_routine(name)
    if routine is None:
        raise FileNotFoundError(f"Routine not found: {name}")

    mode_val = mode.value if hasattr(mode, "value") else str(mode)
    steps = routine.get("steps") or []
    results: list[dict[str, Any]] = []

    for idx, step in enumerate(steps):
        if not isinstance(step, dict):
            raise ValueError(f"Routine step {idx} must be an object")

        target_spec = _extract_target_spec(step)
        matched: dict[str, Any] | None = None
        if target_spec is not None:
            matched = match_semantic_element(target_spec, a11y_elements)
            if matched is None:
                raise SemanticTargetNotFoundError(
                    f"Routine '{name}' step {idx} could not match target {target_spec!r} in live a11y_elements"
                )

        command = _build_command_from_step(step, matched)
        target_tag = matched.get("tag") if matched is not None else None
        target_bounds = matched.get("bounds") if matched is not None else None

        # Evaluate via SafetyPolicy; catch SafetyBlockedError if raised by policy.
        try:
            verdict = _evaluate_policy(
                policy,
                command,
                mode,
                matched,
                a11y_elements,
                active_app=str(routine.get("app_key") or ""),
            )
        except Exception as exc:
            # Treat SafetyBlockedError (or policy refusal exceptions) as blocked step.
            verdict = {
                "allowed": False,
                "requires_confirm": False,
                "risk_category": "destructive",
                "reason": str(exc),
            }

        sanitized_matched = None
        if matched is not None:
            sanitized_matched = dict(matched)
            if sanitized_matched.get("is_password"):
                sanitized_matched["value"] = None

        results.append(
            {
                "step_index": idx,
                "command": command,
                "mode": mode_val,
                "target_tag": target_tag,
                "target_bounds": target_bounds,
                "matched_element": sanitized_matched,
                "allowed": bool(verdict["allowed"]),
                "requires_confirm": bool(verdict["requires_confirm"]),
                "risk_category": verdict.get("risk_category"),
                "reason": str(verdict.get("reason") or ""),
            }
        )

    return results


__all__ = [
    "SemanticTargetNotFoundError",
    "match_semantic_element",
    "replay_routine",
]
