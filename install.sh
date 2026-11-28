#!/usr/bin/env bash
# drashyam one-line installer for Linux / macOS / Termux
set -euo pipefail

REPO="${DRASHYAM_REPO:-kartikkparik/drashyam}"
INSTALL_DIR="${DRASHYAM_INSTALL_DIR:-$HOME/.local/bin}"

OS="$(uname -s | tr '[:upper:]' '[:lower:]')"
ARCH="$(uname -m)"
case "$ARCH" in
  x86_64|amd64) ARCH="x86_64" ;;
  aarch64|arm64) ARCH="aarch64" ;;
  *) echo "unsupported arch: $ARCH" >&2; exit 1 ;;
esac

if [ "$OS" = "darwin" ]; then OS="macos"; fi
ASSET="drashyam-${OS}-${ARCH}.tar.gz"
BASE="https://github.com/${REPO}/releases/latest/download"

echo "→ installing ${ASSET} to ${INSTALL_DIR}"
mkdir -p "$INSTALL_DIR"
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

curl -fsSL "${BASE}/${ASSET}" -o "${TMP}/drashyam.tar.gz"
tar -xzf "${TMP}/drashyam.tar.gz" -C "$TMP"

# Find the binary inside the archive.
BIN="$(find "$TMP" -name drashyam -type f | head -n1)"
if [ -z "$BIN" ]; then
  echo "binary not found in archive" >&2; exit 1
fi

install -m 0755 "$BIN" "${INSTALL_DIR}/drashyam"
echo "✓ installed: ${INSTALL_DIR}/drashyam"

# Ensure ~/.local/bin is on PATH for Termux/Linux shells.
case ":$PATH:" in
  *":${INSTALL_DIR}:"*) ;;
  *)
    SHELL_RC="$HOME/.bashrc"
    [ -f "$HOME/.zshrc" ] && SHELL_RC="$HOME/.zshrc"
    echo "export PATH=\"${INSTALL_DIR}:\$PATH\"" >> "$SHELL_RC"
    echo "→ added ${INSTALL_DIR} to PATH in ${SHELL_RC} (restart shell or: source ${SHELL_RC})"
    ;;
esac

echo "run: drashyam"
