#!/usr/bin/env bash
set -euo pipefail

# Builds Openfall frontend + Tauri macOS .app and .dmg bundle with staged
# brain/src/openfall_brain and protocol/openfall-protocol.v1.json resources,
# optionally applies sign_dev.sh, and packages the final .dmg.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
DESKTOP_DIR="${REPO_ROOT}/desktop"
BRAIN_SRC_DIR="${REPO_ROOT}/brain/src/openfall_brain"
PROTOCOL_SRC_FILE="${REPO_ROOT}/protocol/openfall-protocol.v1.json"

STAGING_ROOT="${SCRIPT_DIR}/staging"
RESOURCES_DIR="${STAGING_ROOT}/resources"
STAGED_BRAIN_DIR="${RESOURCES_DIR}/openfall_brain"
STAGED_PROTOCOL_FILE="${RESOURCES_DIR}/protocol/openfall-protocol.v1.json"

if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "[build_dmg] Error: macOS (Darwin) is required to build .app / .dmg bundles." >&2
  exit 1
fi

if [[ "${OPENFALL_LEGACY_BRAIN:-0}" != "1" ]]; then
  cd "${DESKTOP_DIR}"
  if [[ "${SKIP_FRONTEND_BUILD:-0}" != "1" ]]; then
    npm ci
  fi
  native_args=(build --bundles app,dmg)
  if [[ -n "${OPENFALL_MACOS_TARGET:-}" ]]; then
    native_args+=(--target "${OPENFALL_MACOS_TARGET}")
  fi
  npm run tauri -- "${native_args[@]}"
  exit 0
fi

for required in "${DESKTOP_DIR}" "${BRAIN_SRC_DIR}" "${PROTOCOL_SRC_FILE}"; do
  if [[ ! -e "${required}" ]]; then
    echo "[build_dmg] Error: Required path missing: ${required}" >&2
    exit 1
  fi
done

# 1. Stage brain/src/openfall_brain (excluding __pycache__ / *.pyc) and protocol schema
rm -rf "${RESOURCES_DIR}"
mkdir -p "${STAGED_BRAIN_DIR}" "$(dirname "${STAGED_PROTOCOL_FILE}")"

rsync -a --delete \
  --exclude '__pycache__' \
  --exclude '*.pyc' \
  --exclude '*.pyo' \
  "${BRAIN_SRC_DIR}/" "${STAGED_BRAIN_DIR}/"

cp "${PROTOCOL_SRC_FILE}" "${STAGED_PROTOCOL_FILE}"
echo "[build_dmg] Staged openfall_brain and openfall-protocol.v1.json under ${RESOURCES_DIR}"

# 2. Generate temporary Tauri --config JSON overlay injecting bundle.resources
OVERLAY_JSON="$(mktemp "${TMPDIR:-/tmp}/openfall-tauri-macos-overlay.XXXXXX")"
mv "${OVERLAY_JSON}" "${OVERLAY_JSON}.json"
OVERLAY_JSON="${OVERLAY_JSON}.json"
trap 'rm -f "${OVERLAY_JSON}"' EXIT

STAGED_BRAIN_DIR="${STAGED_BRAIN_DIR}" \
STAGED_PROTOCOL_FILE="${STAGED_PROTOCOL_FILE}" \
SCRIPT_DIR="${SCRIPT_DIR}" \
OVERLAY_JSON="${OVERLAY_JSON}" \
python3 - <<'PY'
import json
import os
from pathlib import Path

staged_brain = os.environ["STAGED_BRAIN_DIR"].rstrip("/") + "/"
staged_protocol = os.environ["STAGED_PROTOCOL_FILE"]
entitlements = os.path.join(os.environ["SCRIPT_DIR"], "entitlements.plist")

overlay = {
    "bundle": {
        "resources": {
            staged_brain: "python/brain_src/openfall_brain/",
            staged_protocol: "protocol/openfall-protocol.v1.json",
        },
        "macOS": {
            "entitlements": entitlements,
        },
    }
}
Path(os.environ["OVERLAY_JSON"]).write_text(json.dumps(overlay, indent=2), encoding="utf-8")
PY
echo "[build_dmg] Generated temporary Tauri overlay config: ${OVERLAY_JSON}"

# 3. Build frontend assets unless skipped
cd "${DESKTOP_DIR}"
if [[ "${SKIP_FRONTEND_BUILD:-0}" != "1" ]]; then
  echo "[build_dmg] Installing and building desktop frontend..."
  npm ci
  npm run build
fi

# 4. Build Tauri macOS .app and .dmg
TAURI_ARGS=(build --bundles app,dmg --config "${OVERLAY_JSON}")
if [[ -n "${OPENFALL_MACOS_TARGET:-}" ]]; then
  TAURI_ARGS+=(--target "${OPENFALL_MACOS_TARGET}")
fi

if cargo tauri --version >/dev/null 2>&1; then
  echo "[build_dmg] Running: cargo tauri ${TAURI_ARGS[*]}"
  cargo tauri "${TAURI_ARGS[@]}"
else
  echo "[build_dmg] Running: npx tauri ${TAURI_ARGS[*]}"
  npx tauri "${TAURI_ARGS[@]}"
fi

TARGET_SUBDIR="release"
if [[ -n "${OPENFALL_MACOS_TARGET:-}" ]]; then
  TARGET_SUBDIR="${OPENFALL_MACOS_TARGET}/release"
fi

BUNDLE_DIR="${DESKTOP_DIR}/src-tauri/target/${TARGET_SUBDIR}/bundle"
APP_BUNDLE="${BUNDLE_DIR}/macos/Openfall.app"
DMG_DIR="${BUNDLE_DIR}/dmg"

# 5. Apply stable dev signing when configured, and repackage .dmg if re-signed
if [[ "${OPENFALL_DEV_SIGN:-0}" == "1" || -n "${OPENFALL_CODESIGN_IDENTITY:-}" ]]; then
  echo "[build_dmg] Applying dev code signing via sign_dev.sh..."
  "${SCRIPT_DIR}/sign_dev.sh" "${APP_BUNDLE}"

  mkdir -p "${DMG_DIR}"
  DMG_OUT="${DMG_DIR}/Openfall_${OPENFALL_VERSION:-0.1.0}.dmg"
  rm -f "${DMG_OUT}"
  hdiutil create -volname "Openfall" -srcfolder "${APP_BUNDLE}" -ov -format UDZO "${DMG_OUT}"
  echo "[build_dmg] Repackaged signed DMG: ${DMG_OUT}"
fi

echo "[build_dmg] macOS bundle artifacts in ${BUNDLE_DIR}:"
find "${BUNDLE_DIR}" -maxdepth 2 \( -name "*.app" -o -name "*.dmg" \) -print
