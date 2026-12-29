#!/usr/bin/env bash
# Wraps the already-built polystnx binary into an AppImage.
# Usage: build-appimage.sh <path-to-polystnx-binary> <version> <out-path> [pdfium-dir]
# pdfium-dir: the output of ../fetch-pdfium.sh (PDF manuals).
set -euo pipefail

BIN="$1"
VERSION="$2"
OUT="$3"
PDFIUM="${4:-}"

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

APPDIR="$WORK/PSX_Xperience.AppDir"
mkdir -p "$APPDIR/usr/bin"
cp "$BIN" "$APPDIR/usr/bin/polystnx"
chmod +x "$APPDIR/usr/bin/polystnx"
if [ -n "$PDFIUM" ]; then
  cp "$PDFIUM/libpdfium.so" "$PDFIUM/pdfium-LICENSE.txt" "$APPDIR/usr/bin/"
fi
cp "$HERE/polystnx.desktop" "$APPDIR/polystnx.desktop"
cp "$HERE/polystnx.png" "$APPDIR/polystnx.png"
cat > "$APPDIR/AppRun" << 'EOF'
#!/bin/sh
HERE="$(dirname "$(readlink -f "$0")")"
exec "$HERE/usr/bin/polystnx" "$@"
EOF
chmod +x "$APPDIR/AppRun"

TOOL="$WORK/appimagetool.AppImage"
curl -fsSL -o "$TOOL" \
  https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage
chmod +x "$TOOL"

rm -f "$OUT"
# --appimage-extract-and-run: runners often lack FUSE, this sidesteps it.
"$TOOL" --appimage-extract-and-run "$APPDIR" "$OUT"
echo "wrote $OUT"
