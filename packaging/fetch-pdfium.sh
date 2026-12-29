#!/usr/bin/env bash
# Baixa o pdfium (o leitor de manuais usa para desenhar as páginas dos PDFs),
# confere o SHA-256 e deixa a biblioteca e a licença numa pasta.
# Uso: fetch-pdfium.sh <mac-arm64|mac-x64|linux-x64|win-x64> <pasta>
#
# A versão tem que ser a da feature `pdfium_…` do pdfium-render no
# crates/app/Cargo.toml: com outra, falta função na biblioteca e o app não a
# carrega.
# Para trocar: mude TAG e os hashes (o campo "digest" dos assets da
# release em https://github.com/bblanchon/pdfium-binaries/releases).
set -euo pipefail

TAG="chromium/7881"
TARGET="$1"
OUT="$2"

case "$TARGET" in
  mac-arm64) SHA=52e94ca5aa8847934330daf3f8150c190682c5ca93831468794f8b90d4392e40 LIB=lib/libpdfium.dylib ;;
  mac-x64)   SHA=6dedf83990e0e3d6b7c93c9e7589c5a126b0ae14b7464d76120cff7a26afb18b LIB=lib/libpdfium.dylib ;;
  linux-x64) SHA=1470e21b8b4a3b4ad7f85684e2da11d94f3b69a86d81dee11b9b6709d927ac1d LIB=lib/libpdfium.so ;;
  win-x64)   SHA=73cc0de638ac2095e7445bf56a38200a5b7c7ca0e9f4ba144598f2457377ac08 LIB=bin/pdfium.dll ;;
  *) echo "plataforma desconhecida: $TARGET" >&2; exit 1 ;;
esac

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

curl -fsSL -o "$WORK/pdfium.tgz" \
  "https://github.com/bblanchon/pdfium-binaries/releases/download/${TAG/\//%2F}/pdfium-$TARGET.tgz"
if command -v sha256sum >/dev/null; then
  GOT="$(sha256sum "$WORK/pdfium.tgz" | cut -d' ' -f1)"
else
  GOT="$(shasum -a 256 "$WORK/pdfium.tgz" | cut -d' ' -f1)"
fi
if [ "$GOT" != "$SHA" ]; then
  echo "SHA-256 do pdfium não confere: $GOT" >&2
  exit 1
fi

mkdir "$WORK/x"
tar -xzf "$WORK/pdfium.tgz" -C "$WORK/x"
mkdir -p "$OUT"
cp "$WORK/x/$LIB" "$OUT/"
cp "$WORK/x/LICENSE" "$OUT/pdfium-LICENSE.txt"
echo "pdfium $TAG ($TARGET) em $OUT"
