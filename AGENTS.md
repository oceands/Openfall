# AGENTS.md — Openfall Coding Agent Guide

Openfall is an open-source, ultra-low-latency desktop voice + vision computer-use agent for **Windows** and **macOS**. The default runtime is a Rust-owned Tauri v2 desktop agent. The Python 3.11 Brain remains an opt-in development compatibility path over a strict loopback WebSocket protocol.

---

## Architecture Overview

1. **Native Desktop Engine & Shell (`desktop/src-tauri/`, Rust + Tauri v2)**
   - **Native Agent** (`agent.rs`, `model_provider.rs`, `native_speech.rs`, `native_storage.rs`): deterministic direct commands, bounded action batches with fresh target checks before dispatch, a persistent restricted Codex session per task, direct provider HTTP API and official account CLI adapters, local Whisper, credential storage and saved routines. React is the presentation layer.
   - **OS Keyring Secrets (`src/keyring_store.rs`)**: Stores API keys exclusively in Windows Credential Manager / macOS Keychain (and `MemorySecretStore` in tests). Secrets are scrubbed from logs/errors (`scrub_secrets`), read by Rust provider clients. Legacy-only secret injection and hot reload is handled by `BrainSupervisor::restart`.
   - **Native Drivers (`src/driver/`)**:
     - `driver/windows/`: Persistent DXGI Desktop Duplication + GDI `BitBlt` fallback (`capture.rs`), fail-closed `PrivateApp` pixel black-masking (`mask_rgba_outside_rects`), non-self process/window tracking + running-app picker (`process.rs`), task-bound Background windows with accessibility-only observation and Windows UI Automation + `PostMessageW` (`uia.rs`), and tagged `SendInput` (`OPENFALL_INPUT_TAG`) with human-takeover yielding (`input.rs`).
     - `driver/macos/`: ScreenCaptureKit (`SCScreenshotManager`) Objective-C shim (`sck_capture.m`, `capture.rs`) compiled via `build.rs`, `AXUIElement` tree walk & Background `AXPress` (`ax.rs`), `NSWorkspace`/`sysctl` identity (`process.rs`), and `CGEvent` Drive input (`input.rs`).
     - `driver/capture.rs`: Downscales screenshots, hashes frames (`frame_hash`), filters animated banners, and gates unchanged frames before JPEG encoding.
     - `driver/fake.rs`: Cross-platform deterministic mock `OsDriver` for E2E and safety tests.
   - **Safety Client (`src/safety_client.rs`)**: Defense-in-depth enforcement in Rust before any OS action executes: `Guide` refuses mutating actions, `Drive` requires explicit `drive_opt_in`, 30s single-use confirmation tokens fail closed, double-`Esc` emergency stop releases held keys and clears confirmations, and destructive shell commands are hard-blocked.
   - **IPC & WebSocket Client (`src/ws_client.rs`, `src/lib.rs`)**: Manages the 3 Tauri windows (`hud`, `overlay`, `onboarding`), loopback WS auth (`OPENFALL_SESSION_TOKEN`), binary audio/video frames, and 39 `#[tauri::command]` handlers.

2. **Frontend UI (`desktop/src/`, React 18 + TypeScript + Zustand)**
   - **State Store (`src/useOpenfallStore.ts`)**: Single IPC bridge (`safeInvoke` + `openfall://*` event listeners) and 16 kHz mono PCM Web Audio worklet mic capture.
   - **3 Windows**:
     - `HudWindow.tsx`: Floating command pill that expands into live action activity, settings, and mode controls (`Ctrl+Space` PTT, `Dry-run`/`Background`/`Drive`/`Guide`, target/privacy scope).
     - `OverlayWindow.tsx`: Click-through full-screen transparent overlay (`GuideCanvas.tsx` arrows/circles/highlights/cards, `AiCursor.tsx` animated companion, `ConfirmPill.tsx` 30s safety approval pill).
     - `SettingsWindow.tsx`: Embedded assistant settings with account/API/local/custom server model connections, Private/Background target app selector, OS Keyring secrets, local Whisper model manager, routines and app notes.
     - `OnboardingWindow.tsx`: Seven-step Canyon Ember setup with progress trail, microphone test, AI connection choices, local speech download, permission checks, shortcut practice, and an optional interactive demo.

3. **Optional legacy Python AI Brain (`brain/src/openfall_brain/`)**
   - **Protocol (`protocol.py`)**: Strict Draft 2020-12 JSON schema validation against `protocol/openfall-protocol.v1.json` plus 13-byte binary frame framing (`>BBBHII`).
   - **Server & Loop (`server/session.py`, `server/ws_server.py`)**: Loopback `ws://127.0.0.1` server running the latency pipeline:
     - **~1 ms Instant Grammar (`instant.py`)**: Zero-AI deterministic commands (`stop`, `mode`, `clear guide`, `run <routine>`, `again`/`repeat`, `press <key>`, `scroll`, tabs, zoom, back/forward, `type`, short `open <app>`, `click <a11y_label>`).
     - **Decision Model (`decide/router.py`)**: Routes `instant`/`plan`/`guide`/`routine`/`clarify`, plus mid-task checks (`is_done`, `is_stale`, `is_risky_pixel`) via `local` heuristics, `openai`, or `structured:<provider>`.
     - **Multi-turn Streaming Planner (`providers/`)**: Zero-SDK HTTP/SSE streaming adapters (`openai`, `anthropic`, `gemini`, `openrouter`, `ollama`, `lmstudio`, `demo:scripted`) + `discover.py` loopback auto-discovery, executing an `Observe -> Act -> Wait -> Replan` loop with scrubbed per-app notes injection.
   - **Audio (`brain/src/openfall_brain/audio/`)**: Energy+flux VAD (`vad.py`), chunked streaming/cloud STT via OpenAI/Gemini/whisper.cpp (`stt_batch.py`, `stt_streaming.py`), SHA-256 pinned Hugging Face ONNX STT (`local_onnx.py`), Live speaker PCM playback with barge-in (`playback.py`), and opt-in TTS (`tts.py`).
   - **Live Mode (`brain/src/openfall_brain/live/`)**: WebSocket clients for Gemini Live & OpenAI Realtime using `LIVE_SYSTEM_INSTRUCTION` and mandatory `LiveToolGate` tool routing.
   - **Routines & MCP (`routines/`, `mcp_server/`)**: Semantic element-role replay (`replay.py`), secret-scrubbed CRUD + proposal store (`store.py`, `propose.py`), and loopback/stdio MCP server (`mcp_server/server.py`).

4. **Shared Protocol (`protocol/openfall-protocol.v1.json`)**
   - Single source of truth for all 24 JSON envelope types (`additionalProperties: false`) and 13-byte binary audio/JPEG frames (`16 MiB` cap).

---

## Directory Structure

```text
Openfall/
├── AGENTS.md
├── protocol/
│   └── openfall-protocol.v1.json     # Draft 2020-12 WS envelope + binary frame contract
├── brain/                            # Python 3.11 loopback AI Brain (`openfall_brain`)
│   ├── pyproject.toml                # Zero vendor SDKs (httpx, websockets, jsonschema, numpy, Pillow)
│   ├── src/openfall_brain/
│   │   ├── cli.py                    # `openfall serve|bench|doctor|replay|models|mcp|onnx|routines`
│   │   ├── config.py                 # Loopback validation, env key lookups (never persisted)
│   │   ├── instant.py                # ~1 ms local deterministic command grammar
│   │   ├── protocol.py               # Envelope constructors + schema validator + binary codec
│   │   ├── clock.py                  # 6-clock telemetry (`t_audio_capture_ms` .. `t_total_ms`)
│   │   ├── audio/                    # vad, stt_batch, stt_streaming, local_onnx, playback, tts
│   │   ├── decide/                   # Fast Decision Model + is_done/is_stale/is_risky_pixel
│   │   ├── providers/                # Base prompt + zero-SDK HTTP adapters + local discover
│   │   ├── live/                     # Gemini Live & OpenAI Realtime WS clients
│   │   ├── routines/                 # Semantic replay, CRUD store, auto-proposal builder
│   │   ├── safety/                   # Policy engine, destructive shell blocklist, secret redaction
│   │   ├── mcp_server/               # Loopback/stdio MCP bridge
│   │   └── server/                   # BrainSession & OpenfallWsServer
│   └── tests/                        # pytest test suite (unit, WS E2E, adversarial probes)
├── desktop/                          # Tauri v2 + React TypeScript shell
│   ├── package.json                  # vite, tsc --noEmit, react, zustand, tauri-cli
│   ├── src/                          # HudWindow, OverlayWindow, OnboardingWindow, SettingsWindow, store
│   └── src-tauri/
│       ├── Cargo.toml / build.rs     # Links ScreenCaptureKit Objective-C shim on macOS
│       ├── tauri.conf.json           # 3 windows + installer bundle config
│       ├── src/                      # lib.rs, brain_supervisor, ws_client, safety_client, keyring_store, protocol, driver/
│       └── tests/                    # challenger_probes.rs, fake_driver_e2e.rs, protocol_tests.rs, safety_keyring_tests.rs, windows_e2e.rs
├── packaging/
│   ├── windows/                      # Embedded Python staging & Tauri MSI/NSIS EXE builder
│   └── macos/                        # Entitlements, signing helper, & Tauri .app/.dmg builder
└── .github/workflows/
    ├── ci.yml                        # Protocol, Python, Frontend, Rust Windows & macOS CI
    └── release.yml                   # Native Windows (.msi/.exe) and macOS (Intel/Apple Silicon .dmg) release builds
```

---

## Hard Invariants (Must Never Be Violated)

1. **Zero Vendor LLM SDKs**: `brain/pyproject.toml` and `brain/tests/test_providers.py` forbid `openai`, `anthropic`, `google-genai`, `litellm`, `langchain`. Use native HTTP clients for API, STT, and discovery; official account CLIs may be used in restricted planning mode. Legacy Python uses `httpx` / `websockets`.
2. **Loopback-Only Transport & Local Daemons**: Brain WS (`127.0.0.1` / `::1` / `localhost` only), MCP HTTP (`127.0.0.1` + bearer token), Ollama, LM Studio, and `whisper.cpp` must reject non-loopback URLs. The user-selected Custom Server provider permits explicit HTTPS endpoints or HTTP loopback/private IP addresses. Changing the endpoint invalidates its saved key.
3. **Keyring-Only Secrets**: Never save API keys or tokens to disk prefs/JSON. All logs and notes pass through secret redaction.
4. **Password Field Exclusion & Fail-Closed Privacy**: Never inspect/serialize/type into `IsPassword` / `AXSecureTextField` controls. `PrivateApp` mode must mask non-target pixels (`mask_rgba_outside_rects` on Windows; window-filter ScreenCaptureKit on macOS) and bind `(pid, start_time_ns)` strictly.
5. **Dual-Layer Safety**: The native planner validates its proposed actions and `SafetyClient` enforces; the legacy `SafetyPolicy` (Python) must also enforce `Guide` read-only mode, explicit `Drive` opt-in, 30s single-use confirmation pills, `DoubleEsc` emergency stop, and the destructive shell blocklist.
6. **Cross-Layer IPC Parity**: `desktop/src-tauri/tests/challenger_probes.rs` asserts exact command count/argument parity between `lib.rs` and `useOpenfallStore.ts`, and exact `openfall://*` event parity between Rust and TypeScript. Whenever adding/removing a Tauri command or event, update both sides and `challenger_probes.rs`.

---

## Build, Test & Packaging Commands

### Python Brain
```bash
cd brain
pip install -e ".[dev]"
pytest -v
python -m openfall_brain.cli doctor --ping
python -m openfall_brain.cli bench --offline
```
(In headless/CI tests without speakers, set `OPENFALL_DISABLE_AUDIO_PLAYBACK=1`. Opt-in real Live API smoke test uses `OPENFALL_LIVE_SMOKE=1`.)

### Frontend (`desktop/`)
```bash
cd desktop
npm ci
npm run typecheck
npm run build
```

### Rust & Native Drivers (`desktop/src-tauri/`)
- **Linux / macOS**: `cd desktop/src-tauri && cargo test`
- **Windows (MSVC + Cargo 1.100.1)**: Build/test from an uppercase `C:\` working path inside an MSVC Developer Prompt (`vcvars64.bat`) with `-j 1` to avoid linker/parallel artifact races:
  ```powershell
  cmd /c 'call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul && cd /d C:\Users\Ocean\Openfall\desktop\src-tauri && cargo test -j 1'
  ```
- **Real Windows DXGI + UIA E2E**:
  ```powershell
  $env:OPENFALL_WINDOWS_E2E = "1"
  cmd /c 'call "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat" >nul && cd /d C:\Users\Ocean\Openfall\desktop\src-tauri && cargo test -j 1 --test windows_e2e -- --nocapture'
  ```

### Installers
- **Windows (`.msi` & NSIS `.exe`)**: `./packaging/windows/build_installer.ps1 -Bundles "msi,nsis"`
- **macOS (`.app` & `.dmg`)**: `./packaging/macos/build_dmg.sh`
