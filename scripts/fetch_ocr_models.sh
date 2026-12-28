#!/usr/bin/env bash
# Pre-download the PP-OCRv6 small model assets used by rapidocr-core
# (RapidOCR v3.9.0) into ./models, with SHA-256 verification.
# Useful when the built-in reqwest download fails behind a TLS-intercepting
# proxy (curl can use the system CA store), or for air-gapped preparation.
set -euo pipefail
cd "$(dirname "$0")/.."
DEST="models"
mkdir -p "$DEST"

fetch() { # filename, url, sha256
  local name="$1" url="$2" sha="$3"
  if [[ -f "$DEST/$name" ]] && echo "$sha  $DEST/$name" | sha256sum -c - >/dev/null 2>&1; then
    echo "ok (cached): $name"
    return 0
  fi
  echo "downloading $name"
  curl -fL --retry 3 -o "$DEST/$name.part" "$url"
  echo "$sha  $DEST/$name.part" | sha256sum -c -
  mv "$DEST/$name.part" "$DEST/$name"
}

BASE="https://www.modelscope.cn/models/RapidAI/RapidOCR/resolve"
fetch "PP-OCRv6_det_small.onnx" \
  "$BASE/v3.9.0/onnx/PP-OCRv6/det/PP-OCRv6_det_small.onnx" \
  "090f04abcd9d9a7498bc4ebf677e4cb9bdce1fe4197ddb7e529f1ef44e1ff94f"
fetch "PP-OCRv6_rec_small.onnx" \
  "$BASE/v3.9.0/onnx/PP-OCRv6/rec/PP-OCRv6_rec_small.onnx" \
  "6f327246b50388f3c176ae304bd95767ea6dc0c9ae92153ef8cbe210b3c14884"
fetch "ch_ppocr_mobile_v2.0_cls_mobile.onnx" \
  "$BASE/v3.9.0/onnx/PP-OCRv4/cls/ch_ppocr_mobile_v2.0_cls_mobile.onnx" \
  "e47acedf663230f8863ff1ab0e64dd2d82b838fceb5957146dab185a89d6215c"
fetch "ppocrv6_dict.txt" \
  "$BASE/master/paddle/PP-OCRv6/rec/PP-OCRv6_rec_small/ppocrv6_dict.txt" \
  "b5f2bfe2bdd9448429e3e82b51c789775d9b42f2403d082b00662eb77e401c5d"

echo "models ready in $DEST (PP-OCRv6 small, Apache-2.0)"
