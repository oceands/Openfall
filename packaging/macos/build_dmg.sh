#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "macOS is required to build Openfall .app and .dmg bundles." >&2
  exit 1
fi
cd "${REPO_ROOT}/desktop"
if [[ "${SKIP_FRONTEND_BUILD:-0}" != "1" ]]; then
  npm ci
fi
args=(build --bundles app,dmg)
if [[ -n "${OPENFALL_MACOS_TARGET:-}" ]]; then
  args+=(--target "${OPENFALL_MACOS_TARGET}")
fi
npm run tauri -- "${args[@]}"
