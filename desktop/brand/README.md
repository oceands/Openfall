# Openfall brand kit

## Canyon Ember

See [the design guide](../../DESIGN.md) for the current experience and architecture.

Openfall's mark combines an open ring and an upper-left pointer. The mark uses ember orange and warm carbon, with sandstone for readable text. The Grand Canyon sunset is the visual anchor for first-run setup.

| Color | Hex | Use |
| --- | --- | --- |
| Ember | `#F47B45` | Active controls, pointer, focus and progress |
| Warm carbon | `#171412` | Main background and icon foundation |
| Deep canyon | `#322520` | Inset surfaces and structural controls |
| Red rock | `#A75036` | Supporting accents and depth |
| Sandstone | `#F5E7D6` | Primary text and light surfaces |

Supporting dark neutrals are `#1C1816`, `#211C19`, `#473931` and `#C3ADA0`. Reserve amber for approval and pauses and rose for errors. Use ember as a controlled accent, particularly on dark surfaces.

## Visual assets and typography

- [Brand mark](../public/openfall.svg) — existing pointer geometry recolored in Canyon Ember. The native installer, launcher, tray and icon files share this mark.
- [Canyon landscape](../public/canyon-ember.webp) — original generated sunset artwork depicting the Grand Canyon, used as a full-bleed setup background. The visual prompt called for warm orange sky, stratified sandstone terraces, atmospheric perspective, and dark foreground silhouettes. A restrained drift moves the image gradually across setup.
- Inter Variable is the main UI face. Use weight 400–500 for controls and text and light-to-regular large titles.
- The floating pill has a 30 px corner radius. Expanded panels use a 20 px radius. Controls use 7–10 px radii.

## Interaction

The assistant starts as a draggable pill. It expands for tasks, status, mode controls and integrated settings. Settings categories lead to detail views within the same panel. The onboarding trail has seven steps, prior-step navigation, optional skip controls, a microphone check and an interactive practice step with a reversible native appearance change.

The cursor uses ember fill, a thin warm-carbon outline and subtle animated rings. Waiting for approval and human takeover are amber. The error state is rose. Cursor and landscape movement honor reduced-motion preferences.

Native icons are in `../src-tauri/icons/`. Generate them from `../public/openfall.svg` using the Tauri icon command.

## Artwork provenance

The canyon backdrop was generated with the built-in image generation tool using this prompt:

> Create an original premium desktop assistant onboarding background, 16:9 landscape artwork (no words, logo, interface, people, frames or typography). Stylized cinematic editorial landscape of Arizona's Grand Canyon at an ember-orange golden-hour sunset. A broad luminous muted apricot/orange sky occupies the top 50 percent with a faint sun low at the horizon toward the right. From the middle down, many staggered, recognizable stratified Grand Canyon mesas and steep terraced ridgelines descend into winding valleys; distant hazy dusty peach, darker red-rock sandstone and burnt clay midground, deep dark warm carbon-brown silhouettes in the foreground. Subtle sculptural stratum details, rich atmospheric perspective and soft natural haze, sophisticated modern digital matte painting with realistic geological forms and finely textured rock, clean clear atmospheric silhouettes. Calm, immersive and understated; avoid oversaturated red, neon, mountains with pointed alpine peaks, exaggerated illustration or poster-like styling. Keep the left and lower quarter gently dark and simple for overlaid readable app text; interesting vistas toward right edge. Use Canyon Ember colors #F47B45, #171412, #322520, #A75036, #F5E7D6. Full bleed artwork, horizontal composition.

