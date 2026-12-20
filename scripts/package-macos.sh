#!/usr/bin/env bash
# Builds distributable macOS bundles for OneText:
#   - dist/OneText-<version>-macos-<arch>.dmg  (Drag-to-Applications macOS Disk Image)
#   - dist/OneText-<version>-macos-<arch>.zip  (Zipped OneText.app bundle)
# Pass `--universal` on macOS to build a fat Apple Silicon (arm64) + Intel (x86_64) Universal Binary.

set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="0.2.0"
DIST_DIR="${ROOT_DIR}/dist"
STAGE_DIR="$(mktemp -d)"
trap 'rm -rf "${STAGE_DIR}"' EXIT

UNIVERSAL=0
if [[ "${1:-}" == "--universal" ]]; then
  UNIVERSAL=1
fi

mkdir -p "${DIST_DIR}"
APP_BUNDLE="${STAGE_DIR}/OneText.app"
mkdir -p "${APP_BUNDLE}/Contents/MacOS" "${APP_BUNDLE}/Contents/Resources"

if [[ "${UNIVERSAL}" -eq 1 ]]; then
  ARCH_TAG="universal"
  rustup target add aarch64-apple-darwin x86_64-apple-darwin
  cargo build --release --target aarch64-apple-darwin --manifest-path "${ROOT_DIR}/Cargo.toml"
  cargo build --release --target x86_64-apple-darwin --manifest-path "${ROOT_DIR}/Cargo.toml"
  lipo -create \
    "${ROOT_DIR}/target/aarch64-apple-darwin/release/onetext" \
    "${ROOT_DIR}/target/x86_64-apple-darwin/release/onetext" \
    -output "${APP_BUNDLE}/Contents/MacOS/onetext"
else
  ARCH_TAG="$(uname -m)"
  cargo build --release --manifest-path "${ROOT_DIR}/Cargo.toml"
  cp "${ROOT_DIR}/target/release/onetext" "${APP_BUNDLE}/Contents/MacOS/onetext"
fi

chmod 0755 "${APP_BUNDLE}/Contents/MacOS/onetext"
cp "${ROOT_DIR}/assets/icons/onetext.icns" "${APP_BUNDLE}/Contents/Resources/onetext.icns"
cp "${ROOT_DIR}/packaging/macos/Info.plist" "${APP_BUNDLE}/Contents/Info.plist"

# Ad-hoc sign so macOS Gatekeeper / Apple Silicon allows execution cleanly
if command -v codesign >/dev/null 2>&1; then
  codesign --force --deep --sign - "${APP_BUNDLE}"
fi

ZIP_OUT="${DIST_DIR}/OneText-${VERSION}-macos-${ARCH_TAG}.zip"
rm -f "${ZIP_OUT}"
ditto -c -k --sequesterRsrc --keepParent "${APP_BUNDLE}" "${ZIP_OUT}"

if command -v hdiutil >/dev/null 2>&1; then
  DMG_ROOT="${STAGE_DIR}/dmg_root"
  mkdir -p "${DMG_ROOT}"
  cp -R "${APP_BUNDLE}" "${DMG_ROOT}/OneText.app"
  ln -s /Applications "${DMG_ROOT}/Applications"
  DMG_OUT="${DIST_DIR}/OneText-${VERSION}-macos-${ARCH_TAG}.dmg"
  rm -f "${DMG_OUT}"
  hdiutil create -volname "OneText" -srcfolder "${DMG_ROOT}" -ov -format UDZO "${DMG_OUT}"
  echo "✓ Packaged macOS DMG: ${DMG_OUT}"
fi

echo "✓ Packaged macOS ZIP: ${ZIP_OUT}"
