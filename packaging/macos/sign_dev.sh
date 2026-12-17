#!/usr/bin/env bash
set -euo pipefail

# Signs Openfall.app with a stable local code-signing identity ("Openfall Dev" by
# default, or $OPENFALL_CODESIGN_IDENTITY) and entitlements.plist so macOS
# Accessibility and Screen Recording TCC permissions persist across local rebuilds.

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
APP_PATH="${1:-${REPO_ROOT}/desktop/src-tauri/target/release/bundle/macos/Openfall.app}"
ENTITLEMENTS_PATH="${SCRIPT_DIR}/entitlements.plist"
DEFAULT_IDENTITY="Openfall Dev"
IDENTITY="${OPENFALL_CODESIGN_IDENTITY:-${DEFAULT_IDENTITY}}"
KEYCHAIN_PATH="${OPENFALL_KEYCHAIN:-${HOME}/Library/Keychains/login.keychain-db}"

if [[ "$(uname -s)" != "Darwin" ]]; then
  echo "[sign_dev] Error: macOS (Darwin) is required for codesign." >&2
  exit 1
fi

if [[ ! -d "${APP_PATH}" ]]; then
  echo "[sign_dev] Error: App bundle not found at ${APP_PATH}" >&2
  exit 1
fi

if [[ ! -f "${ENTITLEMENTS_PATH}" ]]; then
  echo "[sign_dev] Error: Entitlements plist not found at ${ENTITLEMENTS_PATH}" >&2
  exit 1
fi

ensure_dev_identity() {
  local identity_name="$1"
  if security find-identity -v -p codesigning "${KEYCHAIN_PATH}" 2>/dev/null | grep -Fq "\"${identity_name}\""; then
    echo "[sign_dev] Found existing codesigning identity: ${identity_name}"
    return 0
  fi

  if [[ "${identity_name}" != "${DEFAULT_IDENTITY}" ]]; then
    echo "[sign_dev] Error: Specified OPENFALL_CODESIGN_IDENTITY '${identity_name}' not found in keychain." >&2
    exit 1
  fi

  echo "[sign_dev] Creating stable local self-signed codesigning identity '${identity_name}'..."
  local tmp_dir
  tmp_dir="$(mktemp -d)"
  trap 'rm -rf "${tmp_dir}"' RETURN

  cat >"${tmp_dir}/openssl.cnf" <<EOF
[req]
distinguished_name = req_distinguished_name
x509_extensions = v3_codesign
prompt = no

[req_distinguished_name]
CN = ${identity_name}
O = Openfall Local Development

[v3_codesign]
keyUsage = critical, digitalSignature
extendedKeyUsage = critical, codeSigning
basicConstraints = critical, CA:false
subjectKeyIdentifier = hash
EOF

  openssl req -x509 -newkey rsa:2048 -nodes \
    -keyout "${tmp_dir}/dev.key" \
    -out "${tmp_dir}/dev.crt" \
    -days 3650 \
    -config "${tmp_dir}/openssl.cnf" >/dev/null 2>&1

  local p12_pass="openfall-local-dev"
  openssl pkcs12 -export \
    -inkey "${tmp_dir}/dev.key" \
    -in "${tmp_dir}/dev.crt" \
    -out "${tmp_dir}/dev.p12" \
    -name "${identity_name}" \
    -passout "pass:${p12_pass}" >/dev/null 2>&1

  security import "${tmp_dir}/dev.p12" \
    -k "${KEYCHAIN_PATH}" \
    -P "${p12_pass}" \
    -T /usr/bin/codesign >/dev/null

  # Trust the self-signed cert specifically for Code Signing in the user keychain.
  security add-trusted-cert -p codeSign -k "${KEYCHAIN_PATH}" "${tmp_dir}/dev.crt"

  if ! security find-identity -v -p codesigning "${KEYCHAIN_PATH}" 2>/dev/null | grep -Fq "\"${identity_name}\""; then
    echo "[sign_dev] Warning: '${identity_name}' imported; verify trust settings in Keychain Access if codesign fails." >&2
  fi
}

ensure_dev_identity "${IDENTITY}"

# Sign any nested Mach-O binaries / shared libraries inside Contents before sealing the bundle.
if [[ -d "${APP_PATH}/Contents" ]]; then
  while IFS= read -r -d '' bin_path; do
    if file -b "${bin_path}" | grep -q "Mach-O"; then
      codesign --force --options runtime --sign "${IDENTITY}" "${bin_path}"
    fi
  done < <(find "${APP_PATH}/Contents" -type f \( -name "*.dylib" -o -name "*.so" -o -perm -111 \) ! -path "${APP_PATH}/Contents/MacOS/*" -print0)
fi

echo "[sign_dev] Signing ${APP_PATH} with identity '${IDENTITY}' and entitlements.plist..."
codesign --force --options runtime \
  --entitlements "${ENTITLEMENTS_PATH}" \
  --sign "${IDENTITY}" \
  "${APP_PATH}"

echo "[sign_dev] Verifying signature..."
codesign --verify --deep --strict --verbose=2 "${APP_PATH}"
echo "[sign_dev] Successfully signed ${APP_PATH}"
