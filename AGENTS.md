# AGENTS.md — Openfall contributor guide

Openfall is an MIT-licensed Windows and macOS desktop computer-use assistant. This file is the working contract for contributors and coding agents. [DESIGN.md](DESIGN.md) describes the product, brand system and architecture; [README.md](README.md) explains the app to users.

## Code map

- `desktop/src/` — React/TypeScript views and Zustand store. `HudWindow.tsx` owns the pill and embedded settings; `OnboardingWindow.tsx` owns the setup experience; `OverlayWindow.tsx` displays guidance, approval and cursor feedback. `useOpenfallStore.ts` is the command/event bridge and Web Audio capture layer.
- `desktop/src-tauri/src/lib.rs` — Tauri application lifecycle, IPC commands, global shortcuts, tray, preferences and permission checks.
- `desktop/src-tauri/src/agent.rs` — request handling, direct commands, bounded planning batches, follow-ups, target revalidation, speech routing and task completion. `core.rs` owns the native state snapshot, selection, action dispatch and events.
- `desktop/src-tauri/src/model_provider.rs` — direct HTTP model adapters, custom endpoint checks and official account connector processes. `local_model.rs` — Ollama setup, resource checks and model pull.
- `desktop/src-tauri/src/native_speech.rs`, `voice_endpoint.rs` — native Whisper and automatic speech endpoint. `keyring_store.rs`, `native_storage.rs`, `preferences.rs` — secrets and non-secret persistence.
- `desktop/src-tauri/src/protocol.rs` — typed action, perception, approval and presentation data. `safety_client.rs` enforces user execution mode and approval rules. `driver/windows/` and `driver/macos/` implement `OsDriver`; `driver/fake.rs` supports deterministic tests.
- `desktop/src-tauri/tests/` — native behavior, command contract, IPC parity, platform helpers, safety and realistic workflow tests. `docs/TESTING.md` tracks functional verification.
- `desktop/public/`, `desktop/brand/`, `docs/images/` — original brand assets and documentation screenshots.
- `packaging/`, `.github/workflows/` — native build and release workflows.

## Required invariants

1. Keep one Rust-owned desktop engine. Use Tauri commands and events via the store for frontend IPC. Update Rust, TypeScript and the parity test together when changing the contract.
2. Use direct HTTP for API providers and restricted official account connectors for account sign-in/planning. Local Ollama, LM Studio and Whisper servers use loopback. Custom server endpoints must be explicitly configured and validated. A changed custom endpoint clears its stored credential.
3. Keys and tokens belong in OS-native credential storage. Never put them in preferences, repository files, screenshots, test output, or child-process command lines. Redact provider errors and notes.
4. Treat model output and observed screen content as untrusted. Allow only typed native action kinds. Never add arbitrary command execution, unrestricted model tools, or unverified pixel actions.
5. Guide remains read-only; Dry-run must produce no side effects; Drive needs opt-in and yields on human input; Background binds to its selected application. Revalidate PID and process start time, exact window where available, tags, bounds and mode before input. Serialize nanosecond identity values losslessly across JavaScript IPC.
6. Exclude password controls from accessibility data and action tagging. Preserve private app capture isolation and elevated-process refusal. Revalidate and fail closed on stale, missing or changed targets.
7. Keep confirmation tokens single-use, tied to the task and action, and limited to 30 seconds. Stop clears confirmations, task state and held input. Do not claim an unverified action succeeded.
8. Preserve current persisted preferences when evolving schemas. Do not silently replace a user's existing provider or model. New connections select an available default model after discovery.
9. Maintain the Canyon Ember experience with the shared CSS tokens, Inter typography and restrained motion. Keep settings within the assistant. Honor reduced motion, usable focus states and keyboard navigation. See [DESIGN.md](DESIGN.md).

## Local development and verification

Install Node.js 22, Rust stable, CMake, LLVM/libclang and platform C/C++ tools. Windows needs the Windows SDK and MSVC; macOS needs Xcode CLI tools.

```sh
cd desktop
npm ci
npm run typecheck
npm run build
cd src-tauri
cargo check --tests
cargo test
```

Windows resource-constrained machines can build and test with `-j 1` in an MSVC developer shell. Preserve the generator used by the existing CMake build cache (for example, `CMAKE_GENERATOR=Ninja`) or use a clean target directory. Ensure `LIBCLANG_PATH` is set if bindgen reports a missing library. For frontend development use `npm run tauri -- dev` from `desktop/`.

Run `cargo test --test challenger_probes` for command/event parity plus safety and driver invariants. `cargo test --test workflow_scenarios` exercises native agent planning with a local deterministic provider and disposable driver state. The real Windows driver test is opt-in (`OPENFALL_WINDOWS_E2E=1 cargo test -j 1 --test windows_e2e -- --nocapture`). That test can create and operate a fixture window; use an isolated test session. For live workflows, use controlled test accounts and documents, and record expected outcomes, time, actual side effects, verification method and limitations in `docs/TESTING.md`.

## Packaging

- Windows: run `packaging/windows/build_installer.ps1 -Bundles "msi,nsis"` or `npm run tauri -- build --bundles msi,nsis` from the desktop directory.
- macOS: run `packaging/macos/build_dmg.sh` on macOS, or `npm run tauri -- build --bundles app,dmg`. Ensure the signing identity and permission descriptions are configured for distribution.
- CI builds the frontend and runs native test suites on Windows and macOS. Tagged releases create artifacts and SHA-256 checksums. Do not publish or alter release assets unless requested.

Before declaring a change complete, run its relevant checks, inspect the normal user entry path, and describe any untested platform or live service dependency accurately. Keep screenshots and fixtures free of private account data.
