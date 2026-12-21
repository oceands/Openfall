# Openfall design and architecture

Openfall is a desktop computer-use assistant. It gives the user one small, consistent surface for speaking, typing, following progress and changing settings. It targets Windows and macOS first, with platform-specific drivers behind a shared Rust engine.

## Product and experience design

### Canyon Ember

The visual system is a warm, low-contrast palette inspired by the Grand Canyon at sunset. Orange marks an available or active control; the surfaces stay quiet so the user's desktop remains the focus.

| Token | Color | Role |
| --- | --- | --- |
| Ember | `#F47B45` | Primary action, focus, microphone, cursor, progress |
| Warm carbon | `#171412` | App foundation and icon background |
| Deep canyon | `#322520` | Structural and inset surfaces |
| Red rock | `#A75036` | Depth and supporting accents |
| Sandstone | `#F5E7D6` | Main foreground text |
| Muted sandstone | `#C3ADA0` | Secondary content |
| Warning | `#EAC179` | Pause, approval and caution |
| Error | `#FF9B9E` | Error and blocked action |

- **Typography:** Inter Variable, regular to medium weights for interfaces and lighter large headings, with clear contrast and spacing.
- **Identity:** An open circular ring and a pointer facing the upper-left. The source artwork is `desktop/public/openfall.svg`, with matching platform app and tray icons.
- **Artwork:** A full-bleed Grand Canyon sunset on first-run setup. Preserve the subdued regions behind copy. Asset provenance is in [the brand kit](desktop/brand/README.md).
- **Motion:** The pill grows around its center, reveals the settings slider on hover, and transitions to a compact expanded panel. Animated feedback communicates listening, thinking, working, confirmation, pause, error and completion. Honor reduced-motion preferences.

![Compact assistant with hover controls](docs/images/pill-hover.png)

### Interface surfaces

| Surface | Responsibility |
| --- | --- |
| Command pill / HUD | Text and microphone input, progress, follow-ups, mode choice, settings and status |
| Onboarding | Welcome, voice setup, AI choice, access, shortcut practice, interactive appearance demo, ready |
| Overlay | Click-through cursor animation, element highlights, guidance and the interactive approval pill |
| Tray / menu bar | Ask, start listening, settings and quit |

Settings are nested inside the expanded pill. Keep the command input available in the primary surface. Optional onboarding steps are reversible or skippable, and a successful connection or microphone check has visible feedback. System prompts and responses use plain conversational language.

![Grand Canyon welcome screen](docs/images/onboarding.png)

![Interactive appearance demonstration](docs/images/setup-demo.png)

## Technical architecture

### One desktop process

| Layer | Implementation | Reasoning |
| --- | --- | --- |
| View | React 18, TypeScript, CSS | Portable web UI with predictable layout and lightweight motion |
| Desktop host | Tauri 2 | Native windows, tray, global shortcuts and command/event bridge |
| Agent | Rust (`agent.rs`, `core.rs`) | One owner of task state, action scheduling and local safety decisions |
| AI | `model_provider.rs` | Native HTTP calls for vendor APIs and local/custom servers, official account connectors through restricted subprocesses |
| Speech | `native_speech.rs`, `voice_endpoint.rs` | Local Whisper inference and silence detection; explicitly selected transcription alternatives |
| Desktop access | `driver/` | Platform adapters implementing the shared `OsDriver` contract |
| Storage | `preferences.rs`, `native_storage.rs`, `keyring_store.rs` | Non-secret local preferences/routines and native OS credential storage |

```mermaid
flowchart TB
    subgraph Presentation[Presentation / webviews]
        HUD[Command pill and settings]
        Setup[Onboarding]
        Overlay[Guides and approval overlay]
        Store[Zustand state and Web Audio]
        HUD --- Store
        Setup --- Store
        Overlay --- Store
    end
    Store <-->|Typed Tauri IPC| Host[lib.rs: windows, hooks, IPC]
    Host --> Core[core.rs: state and action dispatch]
    Host --> Agent[agent.rs: planner and task loop]
    Agent <--> Core
    Agent --> Models[model_provider.rs]
    Host --> Speech[native_speech.rs]
    Models --> Providers[Provider APIs / local model / account CLI]
    Agent --> Safety[safety_client.rs]
    Core --> Safety
    Safety --> Drivers[OsDriver]
    Drivers --> Win[Windows UI Automation / DXGI / Win32]
    Drivers --> Mac[macOS AXUIElement / ScreenCaptureKit / CGEvent]
    Agent --> Storage[Preferences, routines, keyring]
```

The app has no internal socket-based agent service. The native code and the frontend share explicit serialized contracts through Tauri. `protocol.rs` defines in-process action/result, accessibility and presentation data. The model planner parses a bounded JSON action schema and rejects unknown fields and commands. No shell action exists in that schema.

### Task execution and performance

```mermaid
sequenceDiagram
    participant U as User
    participant H as HUD
    participant A as Rust agent
    participant D as OS driver
    participant M as AI provider
    participant S as Safety gate
    U->>H: Ask a question or request an action
    H->>A: Typed request or voice transcript
    alt Built-in desktop command
        A->>S: Validate direct action
    else Multi-step request
        loop Until done or stopped
            A->>D: Observe required target context
            D-->>A: Accessible controls / image
            A->>M: Goal, observation, previous actions
            M-->>A: Answer or action batch (max four)
            A->>S: Validate action and confirmation
            S->>D: Execute verified action
            D-->>A: Result
        end
    end
    A-->>H: Status, progress and final reply
```

The default Background mode uses named controls and semantic OS actions. It binds the task to a verified process identity and, on Windows, stores the exact window handle. Guide is read-only. Drive uses tagged synthetic input with takeover detection. Dry-run passes through the validation path without mutating the target. Direct commands bypass model requests; the ChatGPT connector can reuse a restricted task-scoped session. Batches are limited to four actions; the task budget limits repeated or stale planning. Each action is validated against a fresh target before dispatch. Model latency and the application's accessibility implementation both influence end-to-end speed.

```mermaid
stateDiagram-v2
    [*] --> Idle
    Idle --> Listening: Start voice
    Listening --> Thinking: Speech ends
    Idle --> Thinking: Typed request
    Thinking --> Working: Valid action
    Working --> Thinking: Observe and replan
    Working --> WaitingForApproval: Sensitive action
    WaitingForApproval --> Working: Approved
    WaitingForApproval --> Idle: Refused or expired
    Working --> Paused: Human takeover
    Paused --> Thinking: Carry on
    Thinking --> Idle: Answer / completion / failure
    Working --> Idle: Stop
    Listening --> Idle: Cancel
```

### Trust boundaries and storage

- Input from the screen and models is untrusted. Planning instructions cannot grant additional permissions.
- The execution mode, target identity, screen bounds, accessibility tags and approval token are checked before native input. A changed target fails closed. Password controls are excluded; private scope masks or restricts capture according to the platform.
- The keyring provides secrets directly to the selected provider client. Account connector authentication is owned by its official client. Non-secret preferences and routines use local JSON; changing a custom endpoint clears its old key binding. Existing preferences with retired fields still load because unknown fields are ignored.
- Native speech runs with a SHA-256-pinned Whisper model. Speech and screen context can leave the machine only through explicitly configured providers or user-selected features. Background is limited to the target accessibility tree; Drive and Guide can need visual context.
- An update check reads GitHub release metadata. A newer version appears in the HUD. Selecting the notification opens the release page for an installer download.

### Platform differences

Windows uses UI Automation for semantic control, DXGI/GDI for capture, and tagged Win32 input for Drive. macOS uses AXUIElement, ScreenCaptureKit through a small Objective-C bridge, and CoreGraphics events. Background requires an accessible, open target. Visual canvas controls and some browser actions can still require Drive. Switching foreground apps to work elsewhere is supported for eligible Background actions. Some Windows accessibility providers activate their own window. Openfall attempts to restore the previous foreground window when the target activates without human input. Simultaneous use of the same target window and full unattended visual browser control remain limitations.

## Repository boundaries

```text
Openfall/
  desktop/               UI, assets and Tauri host
    src/                 React windows, state store, input/UI components
    src-tauri/src/        Native agent, driver adapters and provider clients
    src-tauri/tests/      Contract, safety, behavior and workflow tests
  docs/                  Screenshots and functional test report
  packaging/             Native Windows / macOS packaging helpers
  .github/workflows/     CI and version-tag release builds
```

See [AGENTS.md](AGENTS.md) for contributor invariants and test commands. See [functional testing](docs/TESTING.md) for how to validate realistic desktop tasks and judge their outcomes.
