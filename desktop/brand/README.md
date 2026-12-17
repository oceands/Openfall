# Openfall brand kit

Openfall’s identity combines an open ring with a pointer directed toward its upper-left opening, expressing an assistant that acts on the desktop. Use the mark with the Openfall wordmark for assistant and setup headers, and alone for the launcher, system tray, favicon, and compact states.

## Color

| Role | Hex | Use |
| --- | --- | --- |
| Electric Lime | `#B6FF2E` | Active controls, cursor, focus accents, positive progress |
| Carbon Black | `#000F12` | Wordmark, dark surfaces, text on lime, cursor outline |
| Cool Slate | `#E2E8F0` | Light neutral, text on carbon |
| Graphite | `#1E293B` | Supporting structural elements |

Supporting application neutrals are `#F7F9FA` (surface), `#FFFFFF` (paper), `#DCE3E7` (borders), `#162326` (ink) and `#5C6B70` (secondary text). On light surfaces use `#3F6500` for lime-associated text and `#659B00` for controls. Semantic amber and red identify pauses, confirmation and failures. Do not use lime as small text on white.

## Marks and type

- Source mark: `../public/openfall.svg`. Keep the geometry, two-color treatment and clear space intact. Use the asset as a favicon or app avatar.
- Interface typography: Inter Variable for body text and UI controls (400–500), with Space Grotesk Variable for the wordmark, window headings and key titles (540–550). Use medium emphasis sparingly. Both fonts and their licenses are bundled locally in `../public/fonts/`. Use system monospace for keyboard keys, elapsed milliseconds and technical metadata.
- Corners: 7–12 px for controls and cards, 16 px for the assistant shell. Use a single clear primary action in lime, neutral supporting buttons, and a visible focus outline.
- Native icons: `../src-tauri/icons/` contains the generated Windows ICO, macOS ICNS, and standard PNG sizes. Regenerate from the source SVG using `npm run tauri -- icon public/openfall.svg` from `desktop/`.

## Motion

The AI pointer is a separate assistant indicator, movable independently of the system cursor. Its lime fill, thin 1.15 px carbon outline and subtle shadow remain readable over application content. Rings and badges use lighter strokes. For pointer coordinates supplied by the agent, its tip lands at the target. Otherwise, it follows the system pointer with a small offset. It disappears while idle until setup is complete.

| State | Motion and presentation |
| --- | --- |
| Idle | Small, low-emphasis lime pointer following the mouse |
| Listening | Two expanding rings around the pointer tip |
| Thinking | Orbit around the tip and subtle shimmer |
| Working | Smooth target transition and a short landing pulse |
| Guiding | Lime target corners |
| Waiting for approval | Still amber pointer with a pause badge |
| Human takeover | Still amber pointer with a pause badge |
| Done | Lime check badge and one landing pulse |
| Error | Rose pointer, alert badge and one short shake |

Motion honors the system reduced-motion preference. Safety confirmations use a carbon panel, an amber countdown, and explicit Cancel and Allow Now controls.

## Application pattern

The assistant is a compact, draggable desktop panel with voice/text, four execution modes, task activity, privacy scope, settings and hide-to-tray. Activity rows come from the native driver's action events. A completed action is marked with a check; a dry-run result is labeled as simulated. Setup and settings share the same typography, color and control system with a carbon navigation rail and light working area.
