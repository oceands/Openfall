"""Persistent storage for named Openfall routines and per-app notes."""

from __future__ import annotations

import argparse
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import re
import sys
from typing import Any
import uuid


_FALLBACK_SECRET_PATTERNS: tuple[tuple[re.Pattern[str], str], ...] = (
    (re.compile(r"(?i)(authorization\s*:\s*bearer\s+)([^\s\"']+)", re.IGNORECASE), r"\1[REDACTED]"),
    (re.compile(r"(?i)\bbearer\s+[A-Za-z0-9._\-+/=]{8,}"), "Bearer [REDACTED]"),
    (re.compile(r"\bsk-ant-[A-Za-z0-9\-_]{8,}"), "[REDACTED]"),
    (re.compile(r"\bsk-or-[A-Za-z0-9\-_]{8,}"), "[REDACTED]"),
    (re.compile(r"\bsk-[A-Za-z0-9\-_]{10,}"), "[REDACTED]"),
    (re.compile(r"\bAIza[0-9A-Za-z\-_]{16,}"), "[REDACTED]"),
    (re.compile(r"(?i)(api[_-]?key|token|password|secret)\s*[:=]\s*(['\"]?)([^\s'\",;]+)\2"), r"\1=[REDACTED]"),
)


def _scrub(text: str) -> str:
    try:
        from openfall_brain.safety.redact import scrub_text

        cleaned = scrub_text(text)
    except Exception:
        cleaned = text
    for pattern, repl in _FALLBACK_SECRET_PATTERNS:
        cleaned = pattern.sub(repl, cleaned)
    return cleaned


def _scrub_value(value: Any) -> Any:
    if isinstance(value, str):
        return _scrub(value)
    if isinstance(value, list):
        return [_scrub_value(item) for item in value]
    if isinstance(value, dict):
        return {str(k): _scrub_value(v) for k, v in value.items()}
    return value


def default_openfall_dir() -> Path:
    env_home = os.environ.get("OPENFALL_HOME", "").strip()
    if env_home:
        return Path(env_home).expanduser()
    return Path.home() / ".openfall"


def _validate_identifier(raw: str, label: str = "name") -> str:
    cleaned = raw.strip()
    if not cleaned:
        raise ValueError(f"{label} must not be empty")
    if "\x00" in cleaned or "/" in cleaned or "\\" in cleaned or ".." in cleaned:
        raise ValueError(f"Unsafe {label}: {raw!r}")
    return cleaned


def _safe_slug(identifier: str) -> str:
    cleaned = _validate_identifier(identifier)
    slug = re.sub(r"[^A-Za-z0-9._-]+", "_", cleaned).strip("._")
    if not slug:
        slug = "item"
    if slug != cleaned:
        digest = hashlib.sha256(cleaned.encode("utf-8")).hexdigest()[:8]
        return f"{slug}_{digest}"
    return slug


def _atomic_write_json(path: Path, payload: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp_path = path.with_name(f"{path.name}.{uuid.uuid4().hex}.tmp")
    try:
        tmp_path.write_text(json.dumps(payload, indent=2, ensure_ascii=False), encoding="utf-8")
        os.replace(tmp_path, path)
    finally:
        if tmp_path.exists():
            tmp_path.unlink(missing_ok=True)


class RoutineStore:
    """CRUD store for saved routines and per-app notes with secret scrubbing."""

    def __init__(self, root_dir: Path | str | None = None) -> None:
        self.root_dir = Path(root_dir).expanduser() if root_dir is not None else default_openfall_dir()
        self.routines_dir = self.root_dir / "routines"
        self.notes_dir = self.root_dir / "notes"
        self.proposals_dir = self.root_dir / "proposals"

    def _routine_path(self, name: str) -> Path:
        slug = _safe_slug(name)
        return self.routines_dir / f"{slug}.json"

    def _notes_path(self, app_key: str) -> Path:
        slug = _safe_slug(app_key)
        return self.notes_dir / f"{slug}.json"

    def _proposal_path(self, name: str) -> Path:
        slug = _safe_slug(name)
        return self.proposals_dir / f"{slug}.json"

    def list_routines(self) -> list[dict[str, Any]]:
        if not self.routines_dir.is_dir():
            return []
        routines: list[dict[str, Any]] = []
        for path in sorted(self.routines_dir.glob("*.json")):
            try:
                data = json.loads(path.read_text(encoding="utf-8"))
            except (OSError, json.JSONDecodeError):
                continue
            if not isinstance(data, dict) or not data.get("name"):
                continue
            steps = data.get("steps") if isinstance(data.get("steps"), list) else []
            routines.append(
                {
                    "name": str(data["name"]),
                    "description": str(data.get("description") or ""),
                    "app_key": data.get("app_key"),
                    "step_count": len(steps),
                    "steps": steps,
                    "updated_at": data.get("updated_at"),
                }
            )
        routines.sort(key=lambda r: r["name"].lower())
        return routines

    def get_routine(self, name: str) -> dict[str, Any] | None:
        path = self._routine_path(name)
        if not path.is_file():
            return None
        try:
            data = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError):
            return None
        if not isinstance(data, dict):
            return None
        steps = data.get("steps") if isinstance(data.get("steps"), list) else []
        return {
            "name": str(data.get("name") or name),
            "description": str(data.get("description") or ""),
            "app_key": data.get("app_key"),
            "step_count": len(steps),
            "steps": steps,
            "updated_at": data.get("updated_at"),
        }

    def save_routine(self, routine: dict[str, Any]) -> dict[str, Any]:
        if not isinstance(routine, dict):
            raise ValueError("routine must be a JSON object")
        name = _validate_identifier(str(routine.get("name") or ""), "routine name")
        raw_steps = routine.get("steps")
        if not isinstance(raw_steps, list):
            raise ValueError("routine.steps must be a list")

        cleaned_steps: list[dict[str, Any]] = []
        for step in raw_steps:
            if not isinstance(step, dict):
                raise ValueError("each routine step must be a JSON object")
            cleaned_steps.append(_scrub_value(step))

        app_key = routine.get("app_key")
        if app_key is not None:
            app_key = _scrub(str(app_key)) if str(app_key).strip() else None

        record: dict[str, Any] = {
            "name": name,
            "description": _scrub(str(routine.get("description") or "")),
            "app_key": app_key,
            "step_count": len(cleaned_steps),
            "steps": cleaned_steps,
            "updated_at": datetime.now(timezone.utc).isoformat(),
        }
        _atomic_write_json(self._routine_path(name), record)
        return record

    def delete_routine(self, name: str) -> bool:
        path = self._routine_path(name)
        if path.is_file():
            path.unlink()
            return True
        return False

    def get_app_notes(self, app_key: str) -> dict[str, Any]:
        clean_key = _validate_identifier(app_key, "app_key")
        path = self._notes_path(clean_key)
        if not path.is_file():
            return {"app_key": clean_key, "notes": "", "updated_at": None}
        try:
            data = json.loads(path.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError):
            return {"app_key": clean_key, "notes": "", "updated_at": None}
        return {
            "app_key": str(data.get("app_key") or clean_key),
            "notes": str(data.get("notes") or ""),
            "updated_at": data.get("updated_at"),
        }

    def set_app_notes(self, app_key: str, notes: str) -> dict[str, Any]:
        clean_key = _validate_identifier(app_key, "app_key")
        scrubbed_notes = _scrub(str(notes))
        record = {
            "app_key": clean_key,
            "notes": scrubbed_notes,
            "updated_at": datetime.now(timezone.utc).isoformat(),
        }
        _atomic_write_json(self._notes_path(clean_key), record)
        return record

    def save_proposal(self, proposal: dict[str, Any]) -> dict[str, Any]:
        if not isinstance(proposal, dict):
            raise ValueError("proposal must be a JSON object")
        name = _validate_identifier(str(proposal.get("name") or ""), "proposal name")
        raw_steps = proposal.get("steps")
        if not isinstance(raw_steps, list):
            raise ValueError("proposal.steps must be a list")
        cleaned_steps = [_scrub_value(dict(step)) for step in raw_steps if isinstance(step, dict)]
        app_key = proposal.get("app_key")
        if app_key is not None:
            app_key = _scrub(str(app_key)) if str(app_key).strip() else None
        record = {
            "name": name,
            "description": _scrub(str(proposal.get("description") or "")),
            "app_key": app_key,
            "step_count": len(cleaned_steps),
            "steps": cleaned_steps,
            "updated_at": datetime.now(timezone.utc).isoformat(),
        }
        _atomic_write_json(self._proposal_path(name), record)
        return record

    def list_proposals(self) -> list[dict[str, Any]]:
        if not self.proposals_dir.is_dir():
            return []
        proposals: list[dict[str, Any]] = []
        for path in sorted(self.proposals_dir.glob("*.json")):
            try:
                data = json.loads(path.read_text(encoding="utf-8"))
            except (OSError, json.JSONDecodeError):
                continue
            if not isinstance(data, dict) or not data.get("name"):
                continue
            steps = data.get("steps") if isinstance(data.get("steps"), list) else []
            proposals.append(
                {
                    "name": str(data["name"]),
                    "description": str(data.get("description") or ""),
                    "app_key": data.get("app_key"),
                    "step_count": len(steps),
                    "steps": steps,
                    "updated_at": data.get("updated_at"),
                }
            )
        proposals.sort(key=lambda r: r["name"].lower())
        return proposals

    def dismiss_proposal(self, name: str) -> bool:
        path = self._proposal_path(name)
        if path.is_file():
            path.unlink()
            return True
        return False


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(prog="openfall routines", description="Manage saved routines and per-app notes")
    parser.add_argument("--json", action="store_true", dest="as_json", help="Emit JSON output")
    parser.add_argument("--root", default=None, help="Override ~/.openfall root directory")
    sub = parser.add_subparsers(dest="subcommand", required=True)

    p_list = sub.add_parser("list", help="List saved routines")
    p_list.add_argument("--json", action="store_true", dest="as_json")
    p_list.add_argument("--root", default=None)

    p_show = sub.add_parser("show", help="Show a saved routine")
    p_show.add_argument("name")
    p_show.add_argument("--json", action="store_true", dest="as_json")
    p_show.add_argument("--root", default=None)

    p_save = sub.add_parser("save", help="Save or update a routine")
    p_save.add_argument("payload", nargs="?", default=None, help="Routine JSON string or path to JSON file")
    p_save.add_argument("--data", default=None, help="Routine JSON string")
    p_save.add_argument("--file", default=None, help="Path to routine JSON file")
    p_save.add_argument("--name", default=None, help="Routine name")
    p_save.add_argument("--description", default=None, help="Routine description")
    p_save.add_argument("--app-key", default=None, help="Optional target app key")
    p_save.add_argument("--steps", default=None, help="Routine steps JSON array")
    p_save.add_argument("--json", action="store_true", dest="as_json")
    p_save.add_argument("--root", default=None)

    p_del = sub.add_parser("delete", help="Delete a saved routine")
    p_del.add_argument("name")
    p_del.add_argument("--json", action="store_true", dest="as_json")
    p_del.add_argument("--root", default=None)

    p_ng = sub.add_parser("notes-get", help="Get per-app notes")
    p_ng.add_argument("app_key")
    p_ng.add_argument("--json", action="store_true", dest="as_json")
    p_ng.add_argument("--root", default=None)

    p_ns = sub.add_parser("notes-set", help="Set per-app notes")
    p_ns.add_argument("app_key")
    p_ns.add_argument("notes", nargs="?", default=None)
    p_ns.add_argument("--notes", dest="notes_flag", default=None)
    p_ns.add_argument("--json", action="store_true", dest="as_json")
    p_ns.add_argument("--root", default=None)

    p_prop = sub.add_parser("proposals", help="List auto-suggested semantic routine proposals")
    p_prop.add_argument("--json", action="store_true", dest="as_json")
    p_prop.add_argument("--root", default=None)

    p_dprop = sub.add_parser("dismiss-proposal", help="Dismiss an auto-suggested routine proposal")
    p_dprop.add_argument("--name", required=True)
    p_dprop.add_argument("--json", action="store_true", dest="as_json")
    p_dprop.add_argument("--root", default=None)
    return parser


def _load_routine_payload(args: argparse.Namespace) -> dict[str, Any]:
    raw_obj: dict[str, Any] = {}
    raw_str: str | None = args.data
    if args.file:
        raw_str = Path(args.file).read_text(encoding="utf-8")
    elif raw_str is None and args.payload is not None:
        candidate_path = Path(args.payload)
        if not args.payload.lstrip().startswith("{") and candidate_path.is_file():
            raw_str = candidate_path.read_text(encoding="utf-8")
        else:
            raw_str = args.payload
    elif raw_str is None and args.name is None and not sys.stdin.isatty():
        raw_str = sys.stdin.read()

    if raw_str is not None:
        parsed = json.loads(raw_str)
        if not isinstance(parsed, dict):
            raise ValueError("Routine payload must be a JSON object")
        raw_obj.update(parsed)

    if args.name is not None:
        raw_obj["name"] = args.name
    if args.description is not None:
        raw_obj["description"] = args.description
    if args.app_key is not None:
        raw_obj["app_key"] = args.app_key
    if args.steps is not None:
        steps_parsed = json.loads(args.steps)
        if not isinstance(steps_parsed, list):
            raise ValueError("--steps must be a JSON array")
        raw_obj["steps"] = steps_parsed
    return raw_obj


def cli_main(argv: list[str] | None = None) -> int:
    parser = _build_parser()
    try:
        args = parser.parse_args(argv)
    except SystemExit as exc:
        return int(exc.code) if isinstance(exc.code, int) else 2

    as_json = bool(getattr(args, "as_json", False))
    store = RoutineStore(root_dir=getattr(args, "root", None))

    try:
        if args.subcommand == "list":
            result: Any = store.list_routines()
        elif args.subcommand == "show":
            found = store.get_routine(args.name)
            if found is None:
                raise FileNotFoundError(f"Routine not found: {args.name}")
            result = found
        elif args.subcommand == "save":
            payload = _load_routine_payload(args)
            result = store.save_routine(payload)
        elif args.subcommand == "delete":
            deleted = store.delete_routine(args.name)
            result = {"ok": True, "deleted": deleted, "name": args.name}
        elif args.subcommand == "notes-get":
            result = store.get_app_notes(args.app_key)
        elif args.subcommand == "notes-set":
            notes_val = args.notes_flag if args.notes_flag is not None else args.notes
            if notes_val is None:
                notes_val = "" if sys.stdin.isatty() else sys.stdin.read()
            result = store.set_app_notes(args.app_key, notes_val)
        elif args.subcommand == "proposals":
            result = store.list_proposals()
        elif args.subcommand == "dismiss-proposal":
            dismissed = store.dismiss_proposal(args.name)
            result = {"ok": True, "dismissed": dismissed, "name": args.name}
        else:  # pragma: no cover
            parser.print_help()
            return 2
    except ValueError as exc:
        if as_json:
            print(json.dumps({"error": "invalid_routine", "message": str(exc)}))
        else:
            print(f"Error: {exc}", file=sys.stderr)
        return 2
    except FileNotFoundError as exc:
        if as_json:
            print(json.dumps({"error": "not_found", "message": str(exc)}))
        else:
            print(f"Error: {exc}", file=sys.stderr)
        return 1
    except Exception as exc:
        if as_json:
            print(json.dumps({"error": "routine_error", "message": str(exc)}))
        else:
            print(f"Error: {exc}", file=sys.stderr)
        return 1

    if as_json:
        print(json.dumps(result))
    else:
        print(json.dumps(result, indent=2))
    return 0


__all__ = ["RoutineStore", "cli_main", "default_openfall_dir"]
