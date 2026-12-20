#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN_SRC="${ROOT_DIR}/target/release/onetext"

if [[ ! -x "${BIN_SRC}" ]]; then
  echo "Building release binary..."
  "${HOME}/.cargo/bin/cargo" build --release --manifest-path "${ROOT_DIR}/Cargo.toml"
fi

"${BIN_SRC}" --install-desktop
