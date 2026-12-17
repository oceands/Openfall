"""Safety policy enforcement: confirmation gates, destructive shell blocks, guide refusal, and LiveToolGate."""

from __future__ import annotations

import re
from dataclasses import dataclass
from typing import Any

from openfall_brain.protocol import ExecutionMode, RiskCategory
from openfall_brain.safety.redact import scrub_dict, scrub_text

NON_MUTATING_ACTIONS: frozenset[str] = frozenset({"say", "done", "abort", "wait"})
MUTATING_ACTIONS: frozenset[str] = frozenset(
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
LIVE_READONLY_TOOLS: frozenset[str] = frozenset({"find", "check", "say"})
LIVE_MUTATING_TOOLS: frozenset[str] = frozenset({"act", "task"})

# Normalized hard-blocked destructive shell patterns
_DESTRUCTIVE_SHELL_PATTERNS: tuple[tuple[str, re.Pattern[str]], ...] = (
    ("mkfs", re.compile(r"\bmkfs(?:\.[a-z0-9]+)?\b")),
    ("dd_if", re.compile(r"\bdd\s+if=")),
    ("fork_bomb", re.compile(r":\s*\(\s*\)\s*\{\s*:\s*\|\s*:\s*&\s*\}\s*;\s*:")),
    ("format_drive", re.compile(r"\bformat\s+[a-z]:")),
    ("del_sq", re.compile(r"\bdel\b[^|;&]*\s(?:/s\s*/q|/q\s*/s|/f\s*/s\s*/q|/s\s*/f\s*/q)(?:\s|$)")),
    ("rd_sq", re.compile(r"\b(?:rd|rmdir)\b[^|;&]*\s(?:/s\s*/q|/q\s*/s)(?:\s|$)")),
    ("remove_item_recurse_force", re.compile(r"\bremove-item\b.*-recurse.*-force|\bremove-item\b.*-force.*-recurse")),
    ("shutdown", re.compile(r"\b(?:shutdown|poweroff|halt|reboot)\b")),
    ("stop_restart_computer", re.compile(r"\b(?:stop-computer|restart-computer)\b")),
    ("diskpart", re.compile(r"\bdiskpart\b")),
    ("bcdedit", re.compile(r"\bbcdedit\b")),
    ("reg_delete_hklm", re.compile(r"\breg\s+delete\s+hklm\b")),
    ("curl_pipe_sh", re.compile(r"\b(?:curl|wget)\b[^|]*\|\s*(?:env\s+)?(?:[a-z0-9_./-]+/)?(?:ba|z|da|a)?sh\b")),
    ("irm_pipe_iex", re.compile(r"\b(?:irm|iwr|invoke-restmethod|invoke-webrequest)\b[^|]*\|[^|;]*\b(?:iex|invoke-expression)\b")),
)

_DANGEROUS_RM_TARGETS: frozenset[str] = frozenset({"/", "/*", "~", "~/*", "*"})

_RISK_RULES: tuple[tuple[str, re.Pattern[str]], ...] = (
    (
        RiskCategory.CREDENTIALS.value,
        re.compile(
            r"\b(?:password|passcode|pin\s+code|secret\s*key|api\s*key|private\s*key|ssh\s*key|2fa|otp|totp|credential|credentials|keychain|seed\s*phrase|recovery\s*phrase)\b",
            re.IGNORECASE,
        ),
    ),
    (
        RiskCategory.PAYMENT.value,
        re.compile(
            r"\b(?:pay\b|payment|purchase|buy\s+now|checkout|place\s+order|confirm\s+order|wire\s+transfer|send\s+money|bank\s+transfer|credit\s*card|debit\s*card|billing|subscribe|venmo|paypal|stripe)\b",
            re.IGNORECASE,
        ),
    ),
    (
        RiskCategory.DELETE.value,
        re.compile(
            r"\b(?:delete|remove|erase|purge|wipe|uninstall|empty\s+trash|permanently\s+remove|drop\s+table|destroy)\b",
            re.IGNORECASE,
        ),
    ),
    (
        RiskCategory.EMAIL.value,
        re.compile(
            r"\b(?:send\s+(?:an?\s+)?email|reply\s+all|forward\s+email|compose\s+mail|gmail|outlook|thunderbird|mailto:)\b",
            re.IGNORECASE,
        ),
    ),
    (
        RiskCategory.MESSAGING.value,
        re.compile(
            r"\b(?:send\s+(?:a\s+)?message|send\s+dm|direct\s+message|post\s+reply|send\s+tweet|slack|discord|teams|whatsapp|telegram|imessage|signal|sms|text\s+message)\b",
            re.IGNORECASE,
        ),
    ),
)

_SEND_ACTION_RE = re.compile(r"\b(?:send|submit|post|reply|forward|publish|confirm|pay|delete)\b", re.IGNORECASE)
_EMAIL_APP_RE = re.compile(r"\b(?:mail|gmail|outlook|thunderbird|superhuman|spark)\b", re.IGNORECASE)
_MSG_APP_RE = re.compile(r"\b(?:slack|discord|teams|messages|imessage|whatsapp|telegram|signal)\b", re.IGNORECASE)


class SafetyBlockedError(Exception):
    """Raised when an action violates hard safety blocks (e.g., destructive shell)."""

    def __init__(self, message: str, *, pattern: str = "destructive", command: str = "") -> None:
        super().__init__(scrub_text(message))
        self.pattern = pattern
        self.command = scrub_text(command)


@dataclass
class SafetyContext:
    active_app: str = ""
    window_title: str = ""
    target_name: str = ""
    target_role: str = ""
    target_is_password: bool = False
    perception_scope: str = "fullscreen_pixels"
    drive_opt_in: bool = False
    user_intent: str = ""


@dataclass(frozen=True)
class ActionSafetyDecision:
    allowed: bool
    requires_confirm: bool
    risk_category: str | None
    reason: str
    summary: str = ""
    command_preview: str = ""


@dataclass(frozen=True)
class GateDecision:
    allowed: bool
    requires_confirm: bool
    risk_category: str | None
    reason: str
    sanitized_args: dict[str, Any]


def _normalize_shell(cmd: str) -> str:
    text = cmd.replace("`", "").replace("^", "").replace('"', "").replace("'", "")
    text = re.sub(r"\\\r?\n", " ", text)
    text = re.sub(r"\s+", " ", text).strip().lower()
    return text


def _has_destructive_rm(norm: str) -> bool:
    for segment in re.split(r"[;&|\n]+", norm):
        tokens = segment.strip().split()
        if not tokens:
            continue
        rm_idx = None
        for idx, tok in enumerate(tokens):
            if tok == "rm" or tok.endswith("/rm"):
                rm_idx = idx
                break
        if rm_idx is None:
            continue
        has_rec = False
        has_force = False
        has_danger_target = False
        for tok in tokens[rm_idx + 1 :]:
            if tok == "--recursive":
                has_rec = True
            elif tok == "--force":
                has_force = True
            elif tok.startswith("-") and not tok.startswith("--") and len(tok) > 1:
                flags = tok[1:]
                if "r" in flags:
                    has_rec = True
                if "f" in flags:
                    has_force = True
            elif tok in _DANGEROUS_RM_TARGETS:
                has_danger_target = True
        if has_rec and has_force and has_danger_target:
            return True
    return False


def _normalize_mode(mode: ExecutionMode | str) -> ExecutionMode:
    if isinstance(mode, ExecutionMode):
        return mode
    return ExecutionMode(str(mode).lower())


def _command_preview(command: dict[str, Any]) -> str:
    kind = str(command.get("kind", "unknown")).upper()
    parts = [kind]
    if command.get("target_tag"):
        parts.append(str(command["target_tag"]))
    if command.get("app_name"):
        parts.append(repr(str(command["app_name"])))
    if command.get("command"):
        parts.append(repr(scrub_text(str(command["command"]))))
    if command.get("text"):
        parts.append(repr(scrub_text(str(command["text"]))))
    if command.get("key"):
        parts.append(str(command["key"]))
    if command.get("keys"):
        parts.append("+".join(str(k) for k in command["keys"]))
    return " ".join(parts)


class SafetyPolicy:
    """Evaluates desktop actions for hard destructive blocks, mode rules, and confirmation gates."""

    @staticmethod
    def is_destructive_shell(command: str) -> str | None:
        """Return matched pattern name if *command* is a hard-blocked destructive shell string."""
        norm = _normalize_shell(command)
        if not norm:
            return None
        if _has_destructive_rm(norm):
            return "rm_rf_root"
        for name, regex in _DESTRUCTIVE_SHELL_PATTERNS:
            if regex.search(norm):
                return name
        return None

    @staticmethod
    def detect_risk_category(
        command: dict[str, Any],
        context: SafetyContext | None = None,
    ) -> str | None:
        ctx = context or SafetyContext()
        if ctx.target_is_password:
            return RiskCategory.CREDENTIALS.value

        kind = str(command.get("kind", "")).lower()
        if kind in NON_MUTATING_ACTIONS:
            return None

        text_chunks = [
            str(command.get("text", "")),
            str(command.get("command", "")),
            str(command.get("app_name", "")),
            ctx.target_name,
            ctx.target_role,
            ctx.active_app,
            ctx.window_title,
            ctx.user_intent,
        ]
        combined = " ".join(chunk for chunk in text_chunks if chunk)

        for risk_cat, pattern in _RISK_RULES:
            if pattern.search(combined):
                return risk_cat

        # App-context heuristic: pressing Enter / clicking Send inside email or messaging apps
        target_plus_text = f"{ctx.target_name} {command.get('text', '')} {command.get('key', '')}"
        if _EMAIL_APP_RE.search(f"{ctx.active_app} {ctx.window_title}") and (
            _SEND_ACTION_RE.search(target_plus_text) or kind in {"type", "set_value", "hotkey"}
        ):
            if _SEND_ACTION_RE.search(target_plus_text) or (
                kind == "hotkey" and "enter" in [str(k).lower() for k in command.get("keys", [])]
            ):
                return RiskCategory.EMAIL.value
        if _MSG_APP_RE.search(f"{ctx.active_app} {ctx.window_title}") and (
            _SEND_ACTION_RE.search(target_plus_text)
            or (kind == "key" and str(command.get("key", "")).lower() == "enter")
            or (kind == "hotkey" and "enter" in [str(k).lower() for k in command.get("keys", [])])
        ):
            return RiskCategory.MESSAGING.value

        return None

    def evaluate_action(
        self,
        command: dict[str, Any],
        mode: ExecutionMode | str,
        context: SafetyContext | None = None,
    ) -> ActionSafetyDecision:
        """Evaluate a parsed ``CommandAction`` against safety policies."""
        ctx = context or SafetyContext()
        exec_mode = _normalize_mode(mode)
        kind = str(command.get("kind", "")).lower()
        preview = _command_preview(command)

        if kind == "shell":
            raw_cmd = str(command.get("command", ""))
            matched = self.is_destructive_shell(raw_cmd)
            if matched is not None:
                raise SafetyBlockedError(
                    f"Blocked destructive shell command ({matched}): {scrub_text(raw_cmd)}",
                    pattern=matched,
                    command=raw_cmd,
                )

        if exec_mode == ExecutionMode.GUIDE and kind in MUTATING_ACTIONS:
            return ActionSafetyDecision(
                allowed=False,
                requires_confirm=False,
                risk_category=None,
                reason=f"Guide mode refuses mutating action '{kind}'.",
                summary=f"Refused '{kind}' in guide mode",
                command_preview=preview,
            )

        if exec_mode == ExecutionMode.DRIVE and not ctx.drive_opt_in and kind in MUTATING_ACTIONS:
            return ActionSafetyDecision(
                allowed=False,
                requires_confirm=False,
                risk_category=None,
                reason="Drive mode requires explicit drive_opt_in=True.",
                summary="Drive mode not opted in",
                command_preview=preview,
            )

        if ctx.target_is_password and kind in {"invoke", "click", "double_click", "right_click"}:
            return ActionSafetyDecision(
                allowed=True,
                requires_confirm=True,
                risk_category=RiskCategory.CREDENTIALS.value,
                reason="Interaction targets a password field.",
                summary=f"Confirm interaction with password field ({ctx.target_name or 'password'})",
                command_preview=preview,
            )

        risk = self.detect_risk_category(command, ctx)
        if risk is not None:
            return ActionSafetyDecision(
                allowed=True,
                requires_confirm=True,
                risk_category=risk,
                reason=f"Action matches '{risk}' confirmation policy.",
                summary=f"Confirm {risk} action: {preview}",
                command_preview=preview,
            )

        return ActionSafetyDecision(
            allowed=True,
            requires_confirm=False,
            risk_category=None,
            reason="Allowed",
            summary=preview,
            command_preview=preview,
        )


class LiveToolGate:
    """Routes every Live-mode tool invocation through Openfall's safety policy."""

    def __init__(self, policy: SafetyPolicy | None = None) -> None:
        self.policy = policy or SafetyPolicy()

    def evaluate_tool_call(
        self,
        tool_name: str,
        args: dict[str, Any],
        mode: ExecutionMode | str,
        context: SafetyContext | None = None,
    ) -> GateDecision:
        """Validate a Live-mode tool call (`act`, `find`, `check`, `say`, `task`)."""
        ctx = context or SafetyContext()
        exec_mode = _normalize_mode(mode)
        sanitized = scrub_dict(dict(args or {}))
        name = tool_name.strip().lower()

        if name not in (LIVE_READONLY_TOOLS | LIVE_MUTATING_TOOLS):
            return GateDecision(
                allowed=False,
                requires_confirm=False,
                risk_category=None,
                reason=f"Unknown live tool: {tool_name!r}",
                sanitized_args=sanitized,
            )

        # Password field exclusion even on read/check
        if ctx.target_is_password and name in {"check", "find"}:
            return GateDecision(
                allowed=False,
                requires_confirm=False,
                risk_category=RiskCategory.CREDENTIALS.value,
                reason="Refusing to inspect or read password field value.",
                sanitized_args=sanitized,
            )

        if name in LIVE_READONLY_TOOLS:
            return GateDecision(
                allowed=True,
                requires_confirm=False,
                risk_category=None,
                reason=f"Read-only/speech live tool '{name}' allowed.",
                sanitized_args=sanitized,
            )

        # Mutating tools (`act`, `task`)
        if exec_mode == ExecutionMode.GUIDE:
            return GateDecision(
                allowed=False,
                requires_confirm=False,
                risk_category=None,
                reason=f"Guide mode refuses mutating live tool '{name}'.",
                sanitized_args=sanitized,
            )

        if exec_mode == ExecutionMode.DRIVE and not ctx.drive_opt_in:
            return GateDecision(
                allowed=False,
                requires_confirm=False,
                risk_category=None,
                reason="Drive mode requires explicit drive_opt_in=True.",
                sanitized_args=sanitized,
            )

        # Check embedded shell/command strings for hard blocks
        candidate_strings = [
            str(sanitized.get("command", "")),
            str(sanitized.get("shell", "")),
            str(sanitized.get("script", "")),
            str(sanitized.get("instruction", "")),
            str(sanitized.get("goal", "")),
            str(sanitized.get("summary", "")),
            str(sanitized.get("target", "")),
            str(sanitized.get("action", "")),
            str(sanitized.get("text", "")),
        ]
        for candidate in candidate_strings:
            if candidate:
                matched = self.policy.is_destructive_shell(candidate)
                if matched is not None:
                    return GateDecision(
                        allowed=False,
                        requires_confirm=False,
                        risk_category=RiskCategory.DESTRUCTIVE.value,
                        reason=f"Blocked destructive live tool command ({matched}).",
                        sanitized_args=sanitized,
                    )

        # Build synthetic command dict to run standard risk detection
        synthetic_cmd: dict[str, Any] = {
            "kind": str(sanitized.get("kind") or sanitized.get("action") or ("shell" if "command" in sanitized else "invoke")),
            "text": " ".join(
                str(sanitized.get(k, ""))
                for k in ("text", "instruction", "goal", "summary", "target", "action")
                if sanitized.get(k)
            ),
            "command": str(sanitized.get("command", "")),
            "app_name": str(sanitized.get("app_name", "")),
        }
        risk = self.policy.detect_risk_category(synthetic_cmd, ctx)
        if risk is not None:
            return GateDecision(
                allowed=True,
                requires_confirm=True,
                risk_category=risk,
                reason=f"Live tool '{name}' matches '{risk}' confirmation gate.",
                sanitized_args=sanitized,
            )

        # All mutating live tool calls require confirmation under `live_tool` unless dry_run
        requires_confirm = exec_mode != ExecutionMode.DRY_RUN
        return GateDecision(
            allowed=True,
            requires_confirm=requires_confirm,
            risk_category=RiskCategory.LIVE_TOOL.value if requires_confirm else None,
            reason=(
                f"Live tool '{name}' requires user confirmation."
                if requires_confirm
                else f"Live tool '{name}' allowed in dry_run mode."
            ),
            sanitized_args=sanitized,
        )
