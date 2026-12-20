#!/usr/bin/env bash
# Cross-compiles a native 64-bit Windows GUI package (`dist/OneText-0.2.0-windows-x86_64.zip`)
# directly from Linux using `x86_64-pc-windows-gnu` + MinGW-w64 or Zig CC.

set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
export PATH="$HOME/.cargo/bin:/tmp/zig-win:$PATH"
VERSION="0.2.0"
DIST_DIR="$ROOT_DIR/dist"
WRAP_DIR="$(mktemp -d)"
STAGE_DIR="$(mktemp -d)"
trap 'rm -rf "$WRAP_DIR" "$STAGE_DIR"' EXIT

if ! command -v x86_64-w64-mingw32-gcc >/dev/null 2>&1; then
  if ! command -v zig >/dev/null 2>&1; then
    echo "Error: Neither x86_64-w64-mingw32-gcc nor zig found in PATH." >&2
    exit 1
  fi

  cat > "$WRAP_DIR/x86_64-w64-mingw32-gcc" << EOF
#!/usr/bin/env bash
ARGS=()
for arg in "\$@"; do
  case "\$arg" in
    -lsynchronization)
      ARGS+=("-lapi-ms-win-core-synch-l1-2-0")
      ;;
    -lgcc_eh)
      ARGS+=("-lunwind")
      ;;
    --target=x86_64-pc-windows-gnu|*libcompiler_builtins-*.rlib|-Wl,-Bdynamic|-Wl,-Bstatic|-nodefaultlibs|-lmsvcrt|-lmingwex|-lmingw32|-lgcc|-l:libpthread.a|-Wl,--nxcompat|-Wl,--dynamicbase|-Wl,--high-entropy-va|-Wl,--disable-auto-image-base|-Wl,--large-address-aware)
      ;;
    *)
      ARGS+=("\$arg")
      ;;
  esac
done
exec zig cc -target x86_64-windows-gnu "\${ARGS[@]}"
EOF

  cat > "$WRAP_DIR/x86_64-w64-mingw32-g++" << 'EOF'
#!/usr/bin/env bash
exec zig c++ -target x86_64-windows-gnu "$@"
EOF

  cat > "$WRAP_DIR/x86_64-w64-mingw32-ar" << 'EOF'
#!/usr/bin/env bash
exec zig ar "$@"
EOF

  cat > "$WRAP_DIR/x86_64-w64-mingw32-ranlib" << 'EOF'
#!/usr/bin/env bash
exec zig ranlib "$@"
EOF

  cat > "$WRAP_DIR/x86_64-w64-mingw32-dlltool" << 'EOF'
#!/usr/bin/env bash
exec zig dlltool "$@"
EOF

  chmod +x "$WRAP_DIR"/x86_64-w64-mingw32-*
  export PATH="$WRAP_DIR:$PATH"
fi

echo "==> Cross-compiling OneText for Windows x86_64 (DX12 + Vulkan GUI)..."
(cd "$ROOT_DIR" && \
  CC_x86_64_pc_windows_gnu="x86_64-w64-mingw32-gcc" \
  AR_x86_64_pc_windows_gnu="x86_64-w64-mingw32-ar" \
  CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER="x86_64-w64-mingw32-gcc" \
  cargo build --release --target x86_64-pc-windows-gnu)

WIN_PKG="$STAGE_DIR/OneText-${VERSION}-windows-x86_64"
mkdir -p "$WIN_PKG" "$DIST_DIR"

cp "$ROOT_DIR/target/x86_64-pc-windows-gnu/release/onetext.exe" "$WIN_PKG/onetext.exe"
cp "$ROOT_DIR/assets/icons/onetext.ico" "$WIN_PKG/onetext.ico"

cat > "$WIN_PKG/Install-OneText.cmd" << 'EOF'
@echo off
chcp 65001 >nul
echo Installing OneText desktop and Start Menu shortcuts...
"%~dp0onetext.exe" --install-desktop
echo.
echo Done! You can now launch OneText from your Desktop or Start Menu.
pause
EOF

ZIP_OUT="$DIST_DIR/OneText-${VERSION}-windows-x86_64.zip"
rm -f "$ZIP_OUT"
(cd "$STAGE_DIR" && 7z a -tzip "$ZIP_OUT" "OneText-${VERSION}-windows-x86_64" >/dev/null)

echo "✓ Packaged Windows x64 bundle: $ZIP_OUT"
ls -lh "$ZIP_OUT"
