# Openfall

Free, MIT-licensed desktop computer-use assistant for Windows and macOS. Speak or type a request, see its progress, and interact with the applications already on your computer.

[Download the latest release](https://github.com/oceands/Openfall/releases/latest) · [Source and releases](https://github.com/oceands/Openfall)

Openfall is free to install and use. If you connect a paid AI provider, requests are billed through your provider or account.

## Getting started

1. Install the native application for your platform. GitHub release builds include Windows x64 MSI and NSIS installers, and separate macOS Apple Silicon and Intel disk images.
2. Complete setup, optionally test your microphone, and choose your AI.
3. Press Ctrl+Space to speak. You can also type directly into the assistant.
4. Try **Open Calculator**, **Scroll down**, **Show numbers**, or **Type hello** without connecting a model.

macOS requires Accessibility and Screen Recording permission for computer-use tasks. Installers are produced by the release workflow. Signing and notarization depend on the maintainer's signing credentials.

## Connect your AI

| Connection | Providers |
| --- | --- |
| Personal account | ChatGPT through the official Codex CLI, Claude through the official Claude Code CLI |
| API keys | OpenAI, Anthropic, Gemini, OpenRouter |
| On-device models | Ollama and LM Studio (local OpenAI-compatible endpoints) |
| Custom | OpenAI-compatible base URL, with an optional API key |
| No AI | Deterministic desktop commands and accessibility guidance |

For account access, install the official CLI and sign in from Openfall or the CLI. Account-based planning receives accessibility text. Choose a vision-capable model for the API and local-server connections when you need screen understanding.

Voice uses a downloadable, SHA-256-verified multilingual Whisper tiny model (~78 MB) by default. A local whisper.cpp server or an explicitly selected OpenAI transcription backend is also available.

## Control modes

- **Background** — default. Works in the task's bound application using Windows UI Automation or macOS accessibility controls. Windows also pins the target window. Keep it open and unminimized while you use other apps. Use Guide or Drive for visual or pointer-only controls.
- **Guide** — read-only screen or accessibility guidance.
- **Drive** — explicit opt-in for pointer and keyboard control. Human takeover interrupts control.
- **Dry-run** — preview an action before executing it.

Risky actions are reviewed through the native confirmation gate. Press Esc twice to stop immediately. Credentials are stored in Windows Credential Manager or macOS Keychain. Private app scope limits capture to a verified target. Screen analysis sends the selected context to your chosen provider.

## Architecture

```text
TypeScript UI (Tauri webviews)
        │ typed IPC + events
        ▼
Rust NativeAgent
  ├── Direct command routing and task state
  ├── Native HTTP/account model connections
  ├── Local Whisper transcription
  ├── Observe → plan short batches → verify each action → act
  ├── Safety and confirmation gate
  ├── Keyring + local routine storage
  └── OS drivers
        ├── Windows: DXGI/GDI, UI Automation, Win32 input
        └── macOS: ScreenCaptureKit, AXUIElement, CGEvent
```

The Tauri app owns the runtime, permissions, capture, planning, and execution. The React/TypeScript UI renders the assistant, onboarding, settings, guide overlay and cursor. The original Python Brain remains available as an optional development compatibility engine with `OPENFALL_LEGACY_BRAIN=1`, including its experimental realtime, MCP and ONNX features. The standard native installer requires no Python runtime or local WebSocket brain server.

See [AGENTS.md](AGENTS.md) for repository conventions and [the brand kit](desktop/brand/README.md) for identity assets.

## Development

Install Node.js 22, Rust stable, CMake and LLVM/libclang. Windows also needs Visual Studio C++ Build Tools with the Windows SDK, and macOS 14+ needs Xcode command line tools. If bindgen cannot find libclang, set LIBCLANG_PATH to the directory containing the installed libclang library.

```sh
cd desktop
npm ci
npm run typecheck
npm run tauri -- dev
```

Run native tests and create installers from the desktop directory.

```sh
npm run build
cd src-tauri
cargo test
cargo check
cd ..
npm run tauri -- build
```

The release workflow builds and verifies installers and SHA-256 checksums on Windows and macOS, and publishes release assets when a version tag is pushed. The CI configuration also checks the optional Python compatibility engine.

## License

[MIT](LICENSE)

