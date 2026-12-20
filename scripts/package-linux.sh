#!/usr/bin/env bash
# Builds standalone Linux installer packages for OneText:
#   1. dist/OneText-<version>-linux-x86_64.run          (Universal self-extracting 1-click Linux installer)
#   2. dist/onetext-<version>-1-x86_64.pkg.tar.zst      (Native SpinelOS / Arch Linux pacman package, when makepkg is available)
#   3. dist/onetext-<version>-linux-x86_64.tar.gz       (Portable tarball bundle)

set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"

VERSION="0.2.0"
ARCH="$(uname -m)"
DIST_DIR="$ROOT_DIR/dist"
STAGE_DIR="$(mktemp -d)"
trap 'rm -rf "$STAGE_DIR"' EXIT

BIN_PATH="$ROOT_DIR/target/release/onetext"
RELAY_BIN_PATH="$ROOT_DIR/target/release/onetext-relay"
echo "==> Building OneText & onetext-relay release binaries..."
(cd "$ROOT_DIR" && cargo build --release --workspace)

mkdir -p "$DIST_DIR"

# 1. Stage payload hierarchy
PAYLOAD="$STAGE_DIR/payload"
mkdir -p "$PAYLOAD/bin"
mkdir -p "$PAYLOAD/share/applications"
mkdir -p "$PAYLOAD/share/icons/hicolor/scalable/apps"

cp "$BIN_PATH" "$PAYLOAD/bin/onetext"
chmod 0755 "$PAYLOAD/bin/onetext"
cp "$RELAY_BIN_PATH" "$PAYLOAD/bin/onetext-relay"
chmod 0755 "$PAYLOAD/bin/onetext-relay"
cp "$ROOT_DIR/packaging/linux/dev.onetext.OneText.desktop" "$PAYLOAD/share/applications/dev.onetext.OneText.desktop"
cp "$ROOT_DIR/assets/icons/onetext.svg" "$PAYLOAD/share/icons/hicolor/scalable/apps/dev.onetext.OneText.svg"

for sz in 16 32 48 64 128 256 512; do
  mkdir -p "$PAYLOAD/share/icons/hicolor/${sz}x${sz}/apps"
  cp "$ROOT_DIR/assets/icons/onetext-${sz}.png" \
     "$PAYLOAD/share/icons/hicolor/${sz}x${sz}/apps/dev.onetext.OneText.png"
done

PAYLOAD_TAR="$STAGE_DIR/payload.tar.gz"
tar -C "$PAYLOAD" -czf "$PAYLOAD_TAR" .

# 2. Build Portable .tar.gz Bundle
PORTABLE_DIR="$STAGE_DIR/onetext-${VERSION}-linux-${ARCH}"
cp -r "$PAYLOAD" "$PORTABLE_DIR"
cp "$ROOT_DIR/scripts/install-desktop.sh" "$PORTABLE_DIR/install.sh" 2>/dev/null || true
tar -C "$STAGE_DIR" -czf "$DIST_DIR/onetext-${VERSION}-linux-${ARCH}.tar.gz" "onetext-${VERSION}-linux-${ARCH}"

# 3. Build Universal Self-Extracting `.run` Installer
RUN_FILE="$DIST_DIR/OneText-${VERSION}-linux-${ARCH}.run"
cat > "$RUN_FILE" << 'INSTALLER_HEADER'
#!/usr/bin/env bash
set -euo pipefail

APP_NAME="OneText"
APP_ID="dev.onetext.OneText"
VERSION="0.2.0"
MODE="auto"
ACTION="install"
CUSTOM_PREFIX=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --user) MODE="user"; shift ;;
    --system) MODE="system"; shift ;;
    --prefix) CUSTOM_PREFIX="$2"; shift 2 ;;
    --uninstall) ACTION="uninstall"; shift ;;
    -h|--help)
      cat << EOF
OneText v${VERSION} Linux Installer

Usage:
  ./OneText-${VERSION}-linux-x86_64.run [OPTIONS]

Options:
  (default)          Auto-select: installs to ~/.local for normal user, or /usr/local when run with sudo
  --user             Install for current user (~/.local/bin & ~/.local/share)
  --system           Install system-wide (/usr/local/bin & /usr/share — requires root/sudo)
  --prefix <DIR>     Install into a custom prefix directory (<DIR>/bin & <DIR>/share)
  --uninstall        Remove OneText binary, desktop entry, and icons
  -h, --help         Show this help message
EOF
      exit 0
      ;;
    *)
      echo "Unknown option: $1 (use --help for usage)" >&2
      exit 1
      ;;
  esac
done

if [[ -n "$CUSTOM_PREFIX" ]]; then
  BIN_DIR="$CUSTOM_PREFIX/bin"
  SHARE_DIR="$CUSTOM_PREFIX/share"
elif [[ "$MODE" == "system" ]] || { [[ "$MODE" == "auto" ]] && [[ "${EUID:-$(id -u)}" -eq 0 ]]; }; then
  BIN_DIR="/usr/local/bin"
  SHARE_DIR="/usr/share"
else
  BIN_DIR="$HOME/.local/bin"
  SHARE_DIR="$HOME/.local/share"
fi

APPS_DIR="$SHARE_DIR/applications"
ICON_BASE="$SHARE_DIR/icons/hicolor"

refresh_caches() {
  if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$APPS_DIR" >/dev/null 2>&1 || true
  fi
  if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t "$ICON_BASE" >/dev/null 2>&1 || true
  fi
  if command -v xdg-desktop-menu >/dev/null 2>&1; then
    xdg-desktop-menu forceupdate >/dev/null 2>&1 || true
  fi
}

if [[ "$ACTION" == "uninstall" ]]; then
  rm -f "$BIN_DIR/onetext"
  rm -f "$BIN_DIR/onetext-relay"
  rm -f "$APPS_DIR/${APP_ID}.desktop"
  rm -f "$ICON_BASE/scalable/apps/${APP_ID}.svg"
  for sz in 16 32 48 64 128 256 512; do
    rm -f "$ICON_BASE/${sz}x${sz}/apps/${APP_ID}.png"
  done
  refresh_caches
  echo "✓ 已卸载 OneText (前缀: $BIN_DIR / $SHARE_DIR)"
  exit 0
fi

TMP_EXTRACT="$(mktemp -d)"
trap 'rm -rf "$TMP_EXTRACT"' EXIT

ARCHIVE_LINE="$(awk '/^__ONETEXT_PAYLOAD_BELOW__$/ {print NR + 1; exit 0; }' "$0")"
tail -n +"$ARCHIVE_LINE" "$0" | tar -xz -C "$TMP_EXTRACT"

mkdir -p "$BIN_DIR" "$APPS_DIR" "$ICON_BASE/scalable/apps"

install -m 0755 "$TMP_EXTRACT/bin/onetext" "$BIN_DIR/onetext"
install -m 0755 "$TMP_EXTRACT/bin/onetext-relay" "$BIN_DIR/onetext-relay"
install -m 0644 "$TMP_EXTRACT/share/icons/hicolor/scalable/apps/${APP_ID}.svg" \
  "$ICON_BASE/scalable/apps/${APP_ID}.svg"

for sz in 16 32 48 64 128 256 512; do
  mkdir -p "$ICON_BASE/${sz}x${sz}/apps"
  install -m 0644 "$TMP_EXTRACT/share/icons/hicolor/${sz}x${sz}/apps/${APP_ID}.png" \
    "$ICON_BASE/${sz}x${sz}/apps/${APP_ID}.png"
done

sed "s|__ONETEXT_EXEC__|$BIN_DIR/onetext|g" \
  "$TMP_EXTRACT/share/applications/${APP_ID}.desktop" > "$APPS_DIR/${APP_ID}.desktop"
chmod 0644 "$APPS_DIR/${APP_ID}.desktop"

refresh_caches

echo "============================================================"
echo " ✓ OneText v${VERSION} 安装完成！"
echo "------------------------------------------------------------"
echo " 可执行程序 : $BIN_DIR/onetext"
echo " 中继服务器 : $BIN_DIR/onetext-relay"
echo " 桌面启动器 : $APPS_DIR/${APP_ID}.desktop"
echo " 应用图标   : $ICON_BASE/{scalable,16x16..512x512}/apps/${APP_ID}"
echo "------------------------------------------------------------"
echo " 现在可直接在系统应用菜单/Dock 点击 OneText 图标启动，或在终端运行: onetext"
echo " (如需卸载可执行: $0 --uninstall)"
echo "============================================================"
exit 0
__ONETEXT_PAYLOAD_BELOW__
INSTALLER_HEADER

cat "$PAYLOAD_TAR" >> "$RUN_FILE"
chmod 0755 "$RUN_FILE"

# 4. Build Native SpinelOS / Arch Linux `.pkg.tar.zst` Package if `makepkg` is available
if command -v makepkg >/dev/null 2>&1 && [[ "${EUID:-$(id -u)}" -ne 0 ]]; then
  PKG_WORK="$STAGE_DIR/archpkg"
  mkdir -p "$PKG_WORK"
  cp "$PAYLOAD_TAR" "$PKG_WORK/payload.tar.gz"
  cat > "$PKG_WORK/PKGBUILD" << EOF
pkgname=onetext
pkgver=${VERSION}
pkgrel=6
pkgdesc="Native Rust + wgpu 120Hz Code and Feishu-grade Markdown Editor"
arch=('${ARCH}')
url="https://github.com/AllenZhanga/onetext"
license=('MIT' 'Apache-2.0')
depends=('glibc' 'gcc-libs' 'mesa' 'vulkan-icd-loader' 'hicolor-icon-theme')
optdepends=('vulkan-swrast: CPU Vulkan software rendering fallback for GPU-less systems')
options=('!strip' '!debug')
source=('payload.tar.gz')
sha256sums=('SKIP')

package() {
  install -Dm0755 "\$srcdir/bin/onetext" "\$pkgdir/usr/bin/onetext"
  install -Dm0755 "\$srcdir/bin/onetext-relay" "\$pkgdir/usr/bin/onetext-relay"
  install -Dm0644 "\$srcdir/share/icons/hicolor/scalable/apps/dev.onetext.OneText.svg" \
    "\$pkgdir/usr/share/icons/hicolor/scalable/apps/dev.onetext.OneText.svg"
  for sz in 16 32 48 64 128 256 512; do
    install -Dm0644 "\$srcdir/share/icons/hicolor/\${sz}x\${sz}/apps/dev.onetext.OneText.png" \
      "\$pkgdir/usr/share/icons/hicolor/\${sz}x\${sz}/apps/dev.onetext.OneText.png"
  done
  mkdir -p "\$pkgdir/usr/share/applications"
  sed "s|__ONETEXT_EXEC__|/usr/bin/onetext|g" \
    "\$srcdir/share/applications/dev.onetext.OneText.desktop" \
    > "\$pkgdir/usr/share/applications/dev.onetext.OneText.desktop"
  chmod 0644 "\$pkgdir/usr/share/applications/dev.onetext.OneText.desktop"
}
EOF
  (cd "$PKG_WORK" && makepkg -f --nodeps >/dev/null 2>&1) && cp "$PKG_WORK"/*.pkg.tar.* "$DIST_DIR/" || true
fi

echo "==> Packaging complete! Artifacts in $DIST_DIR:"
ls -lh "$DIST_DIR"
