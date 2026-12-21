<p align="center">
  <img src="desktop/public/openfall.svg" width="76" height="76" alt="Openfall logo" />
</p>
<h1 align="center">Openfall</h1>
<p align="center"><strong>Your computer, by voice or text.</strong></p>
<p align="center">An open-source desktop assistant for Windows and macOS. Bring your own AI and work across the apps you already use.</p>
<p align="center">
  <a href="https://github.com/oceands/Openfall/releases/latest">Download Openfall</a> · <a href="#getting-started">Get started</a> · <a href="#build-from-source">Build from source</a> · <a href="DESIGN.md">Design and architecture</a>
</p>

<p align="center">
  <img src="docs/images/setup-demo.png" alt="Openfall's Grand Canyon onboarding, showing the interactive appearance demonstration" width="780" />
</p>

## What is Openfall?

Ask Openfall to guide you through a setting, fill in a form, research a topic, draft a message or perform a series of desktop actions. It understands the current application through accessibility controls and, in supported modes, screen images. A floating command pill stays within reach and expands to show replies, task progress and settings.

Openfall is free and open source under the MIT license. AI requests can count toward your connected account's limits or incur charges from your selected provider. Local model connections are also supported.

<table>
  <tr>
    <td align="center"><img src="docs/images/pill-idle.png" alt="Compact floating Openfall command pill" width="278"/><br/>Always within reach</td>
    <td align="center"><img src="docs/images/pill-hover.png" alt="The command pill expands to reveal settings on hover" width="278"/><br/>Settings on hover</td>
  </tr>
  <tr>
    <td colspan="2" align="center"><img src="docs/images/takeover.png" alt="Openfall pauses after the user takes control, with a Carry on button" width="350"/><br/>You can take over at any time</td>
  </tr>
</table>

## Getting started

1. Download the Windows installer (`.exe` or `.msi`) or the macOS disk image (`.dmg`) for your processor from [GitHub Releases](https://github.com/oceands/Openfall/releases). The release workflow produces Windows x64, macOS Apple Silicon and macOS Intel builds when a version is published.
2. Complete the setup. You can check microphone access, connect an AI, review screen permissions and try the interactive demonstration. Optional steps can be skipped.
3. Press `Ctrl + Space`, tap the microphone or type into the command pill. Openfall detects the end of your speech automatically. Change the shortcut in Settings whenever you like.
4. Try **Open Calculator**, **Scroll down**, **Show numbers**, or **Type hello** for simple built-in requests. Connect an AI for complex planning and questions.

On macOS 14 or later, grant Accessibility and Screen Recording permissions under System Settings → Privacy & Security. Microphone permission is needed if you use voice. Installer signing and notarization depend on maintainer signing credentials.

## Choose how Openfall works

| Mode | What it does | When to use it |
| --- | --- | --- |
| **Background** (default) | Operates accessible controls in the bound application. On Windows the window is pinned for the task. | Continue working in another application while a supported task runs. Keep the target window open and unminimized. |
| **Drive** | Uses the mouse and keyboard after you explicitly enable Drive. It pauses when you take control. | Visual controls, canvas work and interactions that require the foreground. |
| **Guide** | Shows information and highlights where to act. | Learn how to do something yourself. |
| **Dry-run** | Previews a proposed action without applying it. | Inspect the next action before switching to an execution mode. |

When an application exposes limited accessibility information, use Drive or Guide. Background execution depends on the application's accessibility implementation. Some controls can activate their own window, and canvas-based interactions may require Drive. Press `Esc` twice to stop a task and release held input.

## Bring your own AI

<table>
  <tr>
    <td width="62%" valign="top">
      <p><strong>Use an existing account</strong><br/>Connect ChatGPT through the official Codex CLI or Claude through the official Claude Code CLI. Openfall discovers available models where the connector supports a catalog. You can switch models in <em>Your AI</em>.</p>
      <p><strong>API key</strong><br/>OpenAI, Anthropic, Google Gemini and OpenRouter. Keys are stored in your operating system's credential store.</p>
      <p><strong>Local model or other server</strong><br/>Connect Ollama, LM Studio or a compatible endpoint. Openfall checks available memory and disk space for its supported one-device model setup.</p>
      <p><strong>Voice</strong><br/>A downloadable multilingual Whisper tiny model (about 78 MB) runs speech recognition on your machine. A local Whisper server or explicitly selected OpenAI transcription is also supported.</p>
    </td>
    <td align="center"><img src="docs/images/model-picker.png" alt="Openfall's AI connection panel with a connected account and model dropdown" width="320"/></td>
  </tr>
</table>

## Privacy and control

- The native application owns desktop input, permission checks, and execution. It validates the model's proposed actions before dispatch.
- Private app scope binds capture to a verified process identity. Background observes the target's accessibility tree. Drive may use screen images, limited by the chosen scope and platform.
- Screen context from the selected scope is shared with the chosen AI provider. Account connectors and their model capabilities differ. Local models can keep planning on your device.
- Password controls are excluded from accessibility data and interactive tagging. API keys are held by Windows Credential Manager or macOS Keychain.
- Review policies live under **Control & privacy → Ask before**. Sensitive actions require the native confirmation gate, which expires after 30 seconds. A stop, mode change or lost target prevents stale actions from continuing.

## How it works

Openfall uses one native desktop runtime. React and TypeScript handle the interface, Tauri connects the interface to Rust, and the platform drivers use the operating system's accessibility and input APIs.

```mermaid
flowchart LR
    User[Voice or text] --> UI[React command pill]
    UI <-->|Tauri commands and events| Engine[Rust desktop engine]
    Engine --> Speech[Local speech recognition]
    Engine <-->|HTTPS or connector stdio| AI[Selected AI provider]
    Engine --> Safety[Target checks and approvals]
    Safety --> OS[Native platform driver]
    OS --> Apps[Desktop applications]
    OS -->|Accessibility and screen observation| Engine
    Engine --> Local[OS keyring and local preferences]
```

The engine handles direct commands locally. For more involved tasks it observes the target, asks the selected model for a small action batch, verifies each proposed action and executes it through the appropriate driver. The interface receives progress and replies through Tauri events. The optional account connector runs as a restricted child process when selected. No separate Openfall service or Python installation is required.

See [DESIGN.md](DESIGN.md) for architecture, implementation choices, state transitions, security boundaries and the Canyon Ember design system. [AGENTS.md](AGENTS.md) is the contributor and coding-agent guide.

## Build from source

**Prerequisites**

- Node.js 22 and its npm package manager
- Rust stable, CMake and LLVM/libclang (Whisper build dependency)
- Windows: Visual Studio C++ Build Tools with Windows SDK
- macOS: Xcode command-line tools and macOS 14+

```sh
cd desktop
npm ci
npm run typecheck
npm run tauri -- dev
```

For the automated checks, build the frontend assets first, then run Rust tests.

```sh
npm run build
cd src-tauri
cargo test
cargo check
```

Create a native installer with `npm run tauri -- build` from `desktop/`. The platform scripts in `packaging/` offer the same workflow. If bindgen cannot locate libclang, set `LIBCLANG_PATH` to the library directory. On Windows, use the MSVC developer environment and `cargo test -j 1` if the machine is resource constrained.

The GitHub workflow builds native Windows and macOS packages, verifies SHA-256 checksums and publishes assets when a `v*` tag is pushed. See [testing](docs/TESTING.md) for functional scenarios and current verification limits.

## Contributing

Issues and pull requests are welcome. Include the OS, execution mode, reproduction steps and whether the target exposes accessible controls. Please avoid attaching private screen contents or credentials. Read [AGENTS.md](AGENTS.md) before changing the engine, IPC contracts or drivers.

## License

[MIT](LICENSE)
