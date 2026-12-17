# Openfall

Open-source (MIT-licensed), cross-platform (**Windows** and **macOS**) AI desktop automation interface built with **Tauri v2** (Rust core, native OS drivers, React/TypeScript UI) and a **Python 3.11+ AI Brain**.

Openfall implements both **Phase 1** (fast streaming execution, zero-SDK provider adapters, voice/STT/TTS, strict privacy boundaries, and OS safety guardrails) and **Phase 2** (Gemini Live & OpenAI Realtime, 1-click on-device ONNX STT, MCP server, semantic routines & per-app notes, CI & native packaging).

---

## Architecture

```text
+-----------------------------------------------------------------------------+
| Tauri v2 Desktop Shell (desktop/)                                           |
|                                                                             |
|  React / TypeScript UI (desktop/src/)                                       |
|   - HudWindow (compact assistant panel, voice/text, modes, task activity) |
|   - OverlayWindow (click-through canvas: animated AiCursor, GuideCanvas,     |
|                    30s ConfirmPill with pointer pass-through outside pill)  |
|   - OnboardingWindow (6-step setup wizard) & SettingsWindow                 |
|                                                                             |
|  Rust Core & Native Drivers (desktop/src-tauri/)                            |
|   - keyring_store.rs (Win Credential Manager / macOS Keychain; never disk)  |
|   - brain_supervisor.rs (child process + ephemeral OPENFALL_SESSION_TOKEN)  |
|   - safety_client.rs (Guide refusal, Dry-run no-op, Drive opt-in, 2x Esc)   |
|   - driver/windows/ (DXGI/GDI capture, UIA #N tags, SendInput, LL hooks)    |
|   - driver/macos/ (CGWindowList capture, AXUIElement #N, CGEvent, EventTap) |
+--------------------------------------+--------------------------------------+
                                       |
            ws://127.0.0.1:8765/v1/session (Loopback only)
            Text: Draft 2020-12 JSON Envelopes | Binary: 13-byte >BBBHII
                                       |
+--------------------------------------v--------------------------------------+
| Python 3.11+ AI Brain (brain/)                                              |
|   - instant.py (~1 ms deterministic commands, 0 AI calls)                   |
|   - decide/router.py (Fast Decision Model: openai | structured:<p> | local) |
|   - providers/ (Zero-SDK HTTP/SSE: OpenAI, Anthropic, Gemini, OpenRouter,   |
|                 Ollama, LM Studio, demo:scripted)                           |
|   - server/session.py (Line-by-line streaming planner + 6-clock telemetry)  |
|   - safety/ (Confirmation gate, hard-blocked shell patterns, redaction)     |
|   - audio/ (VAD, streaming/batch STT, whisper.cpp loopback, TTS, ONNX STT)  |
|   - live/ (Gemini Live & OpenAI Realtime routed through LiveToolGate)       |
|   - mcp_server/ (stdio & bearer-token 127.0.0.1:8766 HTTP MCP server)       |
|   - routines/ (Semantic role-matched replay & per-app notes)                |
+-----------------------------------------------------------------------------+
```

---

## Brand and interface

Openfall uses the Electric Lime & Carbon identity. The desktop assistant, onboarding, settings, guide overlay, cursor, and native launcher share the same visual system. See the [brand kit](desktop/brand/README.md) for assets, tokens and motion states.

## Capabilities

### Phase 1
- **~1 ms Instant Local Commands**: `stop`, `cancel`, `abort`, `mode <...>`, `clear guide`, `run <routine>`, `press <key>`, `scroll <up|down>` execute locally with zero AI calls.
- **Line-by-Line Streaming Planner**: Emits each `action.command` / `guide.annotate` as soon as a newline arrives from the LLM stream.
- **Fast Decision Model**: Supports `openai` Decisions, `structured:<provider>`, or deterministic offline `local` heuristic fallback.
- **Zero-SDK Provider Adapters**: Thin `httpx`/`websockets` clients for OpenAI, Anthropic, Gemini, OpenRouter, Ollama (`127.0.0.1:11434`), LM Studio (`127.0.0.1:1234`), and built-in offline `demo:scripted`.
- **Voice & Audio Stack**: Web Audio mic capture (`16 kHz` PCM16LE mono, `20 ms` chunks) over 13-byte binary frames, energy + spectral-flux VAD, live `transcript.partial` streaming STT, batch fallback + `whisper.cpp` loopback (`127.0.0.1:8080`), and optional OS native TTS (off by default).
- **6-Clock Telemetry**: Per-turn `t_audio_capture_ms`, `t_stt_ms`, `t_perception_ms`, `t_decide_ms`, `t_plan_first_line_ms`, `t_exec_ms`, and `t_total_ms` recorded in JSONL.

### Phase 2
- **Native Live Mode**: `GeminiLiveClient` and `OpenAiRealtimeClient` streaming audio/images with all tool calls (`act`, `find`, `check`, `say`, `task`) routed through `LiveToolGate`.
- **1-Click On-Device ONNX STT**: Supports `parakeet:v3`, `canary:180m-flash`, `whisper:small`, and `whisper:turbo` via `onnx-asr` with pinned Hugging Face revisions and streaming SHA-256 verification.
- **MCP Server**: `openfall mcp` (`stdio` and bearer-token `127.0.0.1:8766` HTTP) exposing `openfall_observe`, `openfall_run_task`, `openfall_task_status`, `openfall_tasks`, `openfall_act`, `openfall_decide`, `openfall_stop`, and `openfall_set_mode`.
- **Saved Routines & Per-App Notes**: Semantic element-role replay (`run <name>`) matched against live accessibility trees plus secret-scrubbed per-app notes.

---

## Execution Modes

| Mode | Default | Behavior |
|---|---|---|
| `Background` | Yes | Interacts via native accessibility patterns (`IUIAutomation` on Windows, `AXUIElement` on macOS). The OS pointer never moves. |
| `Dry-run` | No | Plans and logs actions as no-op simulations without mutating the desktop. |
| `Drive` | No (Opt-in) | Requires explicit opt-in in Settings. Dispatches tagged `SendInput` / `CGEvent` input (`0x4F50464C`) and immediately yields on untagged human mouse movement. |
| `Guide` | No | Draws arrows, circles, highlights, and answer cards on the click-through overlay (`Esc` clears). All mutating actions are refused client-side in Rust. |

---

## Privacy & Safety Boundaries

- **Zero Telemetry**: Loopback-only IPC (`127.0.0.1`) authenticated with an ephemeral `OPENFALL_SESSION_TOKEN` (`hmac.compare_digest`). No outbound calls except user-configured providers or user-triggered pinned ONNX downloads.
- **Strict Perception Scope**:
  - `fullscreen_pixels`: Change-gated, downscaled (`<= 1920px` width), animated-banner-filtered JPEG pixels only.
  - `private_app`: Bound fail-closed to a single foreground app by `pid` + `start_time_ns`, capturing pixels + `#N` accessibility tags in parallel.
- **Password Field Exclusion**: `UIA_IsPasswordPropertyId` (Windows) and `AXSecureTextField` (macOS) controls always report `value: null` and are excluded from interactive tags and overlay rendering.
- **OS Keyring Secrets**: API keys live in Windows Credential Manager or macOS Keychain via Rust `keyring`, are injected only into the child Brain environment, and are scrubbed from logs/errors/notes.
- **Code-Enforced Safety**: Mandatory 30-second confirmation pill (`Cancel` / `Allow Now`) before messaging, email, deletion, payment, credential entry, or Live tool execution; hard-blocked destructive shell strings; double-`Esc` emergency stop releasing all held keys; Windows elevated Admin foreground detection with an assistant warning.

---

## Setup & Development

### Prerequisites
- Python **3.11+**
- Rust toolchain (**stable**) and platform build tools
- Node.js **18+** & npm

### 1. Python AI Brain
```bash
cd brain
pip install -e ".[dev]"
# Optional on-device ONNX STT support:
# pip install -e ".[onnx,dev]"
```

### 2. Desktop Frontend & Tauri Shell
```bash
cd desktop
npm ci
npm run typecheck
npm run build
```

Run Tauri in development:
```bash
cd desktop
npx tauri dev
```

---

## Verification & Benchmarks

```bash
# Python protocol, Phase 1, and Phase 2 test suite
cd brain
pytest -v

# Offline 6-clock pipeline benchmark (demo:scripted + local decide + synthetic perception)
python -m openfall_brain.cli bench --offline

# Frontend typecheck & bundle
cd desktop
npm run typecheck
npm run build

# Rust core, protocol, safety, keyring & FakeDriver E2E tests
cd desktop/src-tauri
cargo test

# Windows real-backend fixture E2E (Windows only)
$env:OPENFALL_WINDOWS_E2E="1"; cargo test windows_e2e
```

---

## License

MIT License — see [`LICENSE`](LICENSE).
