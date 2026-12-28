#!/usr/bin/env bash
# Download the official ONNX Runtime C/C++ release (CPU, Linux x86_64) into
# vendor/onnxruntime so `cargo build` can link against it dynamically.
#
# Why: `ort`'s default prebuilt static archive (from the Pyke CDN) is compiled
# against a newer libstdc++/glibc than Ubuntu 22.04's GCC 11 provides
# (undefined symbols `_M_replace_cold`, `__isoc23_strtol`). The official
# Microsoft shared library only needs glibc 2.28 / GLIBCXX 3.4.22 and works
# with GCC 11.
#
# Usage:
#   bash scripts/fetch_onnxruntime.sh                 # download into vendor/onnxruntime
#   sudo bash scripts/fetch_onnxruntime.sh --system  # also install into /usr/local/lib + ldconfig
set -euo pipefail

VERSION="1.31.0"
URL="https://github.com/microsoft/onnxruntime/releases/download/v${VERSION}/onnxruntime-linux-x64-${VERSION}.tgz"
SHA256="cc5c72baf5ae5c8238a6841f0897227be2d02826b9cf98eaf02fdefaeeb03a57"

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DEST="$ROOT/vendor/onnxruntime"
TMP="$(mktemp -d "${TMPDIR:-/tmp}/ort_fetch.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

echo "== ContactPilot: fetch ONNX Runtime ${VERSION} (official Linux x86_64 release) =="
if [[ -f "$DEST/lib/libonnxruntime.so.${VERSION}" && "${1:-}" != "--force" ]]; then
  echo "already present: $DEST/lib/libonnxruntime.so.${VERSION}"
else
  echo "downloading $URL"
  curl -fL --retry 3 -o "$TMP/ort.tgz" "$URL"
  echo "${SHA256}  $TMP/ort.tgz" | sha256sum -c -
  rm -rf "$DEST"
  mkdir -p "$DEST"
  tar xzf "$TMP/ort.tgz" -C "$DEST" --strip-components=1
  echo "extracted to $DEST"
fi

if [[ "${1:-}" == "--system" ]]; then
  echo "installing libonnxruntime.so.${VERSION} into /usr/local/lib"
  install -m 755 "$DEST/lib/libonnxruntime.so.${VERSION}" "/usr/local/lib/libonnxruntime.so.${VERSION}"
  ln -sf "libonnxruntime.so.${VERSION}" /usr/local/lib/libonnxruntime.so.1
  ln -sf libonnxruntime.so.1 /usr/local/lib/libonnxruntime.so
  ldconfig
  echo "registered with ldconfig"
fi

echo
echo "Next:"
echo "  cargo test            # .cargo/config.toml already sets ORT_LIB_LOCATION/ORT_PREFER_DYNAMIC_LINK"
echo "If the runtime loader cannot find libonnxruntime.so.1, either re-run with --system,"
echo "or export LD_LIBRARY_PATH=\"$DEST/lib:\$LD_LIBRARY_PATH\" before running binaries."
