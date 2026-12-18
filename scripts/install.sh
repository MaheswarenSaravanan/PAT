#!/usr/bin/env bash
# Installs the latest PAT release for this machine.
# Usage: git clone https://github.com/MaheswarenSaravanan/PAT && bash PAT/scripts/install.sh
#   or:  bash <(curl -sL https://raw.githubusercontent.com/MaheswarenSaravanan/PAT/main/scripts/install.sh)
set -euo pipefail
REPO="MaheswarenSaravanan/PAT"
OS=$(uname -s | tr '[:upper:]' '[:lower:]')
ARCH=$(uname -m)
case "$OS-$ARCH" in
  darwin-arm64)  ASSET="pat-macos-arm64.tar.gz" ;;
  linux-x86_64)  ASSET="pat-linux-x64.tar.gz" ;;
  *) echo "No prebuilt asset for $OS-$ARCH — build from source: cargo build --release" >&2; exit 1 ;;
esac
URL=$(curl -fsSL "https://api.github.com/repos/$REPO/releases/latest" \
  | grep -o "\"browser_download_url\": *\"[^\"]*$ASSET\"" | cut -d'"' -f4)
[ -n "$URL" ] || { echo "Could not find $ASSET in latest release" >&2; exit 1; }
TMP=$(mktemp -d)
curl -fsSL "$URL" | tar -xz -C "$TMP"
DEST="$HOME/.local/bin"
mkdir -p "$DEST"
mv "$TMP/pat" "$DEST/pat"
chmod +x "$DEST/pat"
echo "Installed $DEST/pat"
case ":$PATH:" in *":$DEST:"*) ;; *) echo "Add $DEST to your PATH";; esac
command -v xattr >/dev/null 2>&1 && xattr -d com.apple.quarantine "$DEST/pat" 2>/dev/null || true
"$DEST/pat" --version
